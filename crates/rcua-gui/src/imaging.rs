use super::*;
use rcua_protocol::{GuiMetrics, ImageInfo, ImageOptions, Performance, Profile};
use std::cell::RefCell;

tokio::task_local! {
 pub(super) static NATIVE:std::cell::Cell<Option<(u32,u32)>>;
 static METRICS:RefCell<GuiMetrics>;
 pub(super) static SINCE:String;
}
pub async fn measure<T>(f: impl std::future::Future<Output = T>) -> (T, GuiMetrics) {
    METRICS
        .scope(Default::default(), async {
            let result = NATIVE.scope(Default::default(), f).await;
            (result, METRICS.with(|m| m.take()))
        })
        .await
}
pub(super) fn captured() {
    let _ = METRICS.try_with(|m| m.borrow_mut().capture_count += 1);
}
pub(super) fn phase(name: &str, start: Instant) {
    let _ = METRICS.try_with(|m| {
        *m.borrow_mut().timings.entry(name.into()).or_default() +=
            start.elapsed().as_millis() as u64
    });
}

#[derive(Clone, Copy)]
pub(super) struct Plan {
    profile: Profile,
    quality: u8,
    min: u8,
    budget: usize,
    adaptive_size: bool,
    edge: u32,
    region: Option<[u32; 4]>,
}
impl Plan {
    pub fn new(cfg: Performance, opts: ImageOptions, legacy: Option<u32>) -> Result<Self> {
        let profile = opts.profile.unwrap_or(cfg.profile);
        anyhow::ensure!(
            cfg.allow_hd
                || (!matches!(profile, Profile::Hd | Profile::Original) && opts.region.is_none()),
            "HD and native crops disabled by node"
        );
        let (default, quality) = match profile {
            Profile::Auto => (cfg.max_dimension, cfg.quality),
            Profile::Economy => (1280, 70),
            Profile::Hd => (1920, 92),
            Profile::Original => (0, 0),
        };
        let mut edge = opts.max_dimension.or(legacy).unwrap_or(default).min(4096);
        if !cfg.allow_hd && (edge == 0 || edge > cfg.max_dimension) {
            edge = cfg.max_dimension;
        }
        if let Some([_, _, w, h]) = opts.region {
            anyhow::ensure!(w > 0 && h > 0, "Empty image region");
        }
        Ok(Self {
            profile,
            quality,
            min: cfg.min_quality,
            // Legacy callers do not return a frame ID. Keep their driver pixel space intact.
            adaptive_size: opts.profile == Some(Profile::Auto) || opts.region.is_some(),
            budget: opts.target_kib.unwrap_or(cfg.target_kib).clamp(16, 8192) as usize * 1024,
            edge,
            region: opts.region,
        })
    }
    pub fn capture_edge(self) -> u32 {
        if self.region.is_some() {
            0
        } else {
            self.edge
        }
    }
    pub(super) fn encode(self, mut img: RgbaImage, grid: bool) -> Result<(String, String, ImageInfo)> {
        let (w, h) = img.dimensions();
        let [x, y, rw, rh] = self.region.unwrap_or([0, 0, w, h]);
        anyhow::ensure!(
            rw <= w && rh <= h && x <= w - rw && y <= h - rh,
            "Image region outside capture"
        );
        if self.region.is_some() {
            img = image::imageops::crop_imm(&img, x, y, rw, rh).to_image();
        }
        let mut out = DynamicImage::ImageRgba8(img);
        let mut q = self.quality;
        let mut bytes = vec![];
        let png = self.profile == Profile::Original;
        if self.edge > 0 && rw.max(rh) > self.edge {
            out = out.resize(self.edge, self.edge, FilterType::Triangle);
        }
        if grid {
            draw_coordinate_grid(out.as_mut_rgba8().unwrap(), 1.0);
        }
        if png {
            out.write_to(&mut Cursor::new(&mut bytes), ImageFormat::Png)?;
        } else {
            let rgb = out.to_rgb8();
            image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, q).encode_image(&rgb)?;
            if self.profile == Profile::Auto && bytes.len() > self.budget && q > self.min {
                bytes.clear();
                q = self.min;
                image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, q)
                    .encode_image(&rgb)?;
            }
        }
        // One bounded resize retry for clients using the explicit frame-aware API.
        if self.profile == Profile::Auto
            && self.adaptive_size
            && !grid
            && bytes.len() > self.budget
            && out.width().max(out.height()) > 1280
        {
            let limit = (out.width().max(out.height()) * 9 / 10).max(1280);
            out = out.resize(limit, limit, FilterType::Triangle);
            bytes.clear();
            image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, q)
                .encode_image(&out.to_rgb8())?;
        }
        let format = if png { "png" } else { "jpeg" };
        let native = self.capture_edge() == 0 || w.max(h) < self.capture_edge();
        let info = ImageInfo {
            width: out.width(),
            height: out.height(),
            original_width: native.then_some(w),
            original_height: native.then_some(h),
            region: [x, y, rw, rh],
            profile: self.profile,
            quality: (!png).then_some(q),
            format: format.into(),
            bytes: bytes.len(),
            frame_id: uuid::Uuid::new_v4().to_string(),
        };
        Ok((
            format!("image/{format}"),
            base64::engine::general_purpose::STANDARD.encode(bytes),
            info,
        ))
    }
}

pub(super) type Target = Option<(u32, String, u32, u32)>;
pub(super) struct Frame {
    pub info: ImageInfo,
    pub requires_id: bool,
    pub target: Target,
}
pub(super) fn key(w: Option<&WindowInfo>) -> Target {
    w.map(|w| (w.pid, w.window_id.clone(), w.bounds.width, w.bounds.height))
}
impl Frame {
    pub fn map(&self, actions: &mut [GuiAction]) -> Result<()> {
        let i = &self.info;
        let [left, top, w, h] = i.region;
        let point = |x: &mut i32, y: &mut i32| -> Result<()> {
            anyhow::ensure!(
                *x >= 0 && *y >= 0 && (*x as u32) < i.width && (*y as u32) < i.height,
                "Point outside screenshot"
            );
            *x = (left as u64 + *x as u64 * w as u64 / i.width as u64) as i32;
            *y = (top as u64 + *y as u64 * h as u64 / i.height as u64) as i32;
            Ok(())
        };
        for a in actions {
            match a {
                GuiAction::Click { x, y, .. }
                | GuiAction::Move { x, y }
                | GuiAction::Scroll { x, y, .. } => point(x, y)?,
                GuiAction::Drag {
                    from_x,
                    from_y,
                    to_x,
                    to_y,
                } => {
                    point(from_x, from_y)?;
                    point(to_x, to_y)?;
                }
                _ => {}
            }
        }
        Ok(())
    }
}
impl GuiEngine {
    pub fn configure(&self, cfg: Performance) {
        if cfg.valid() {
            *self.performance.write() = cfg;
        }
    }
    pub(super) async fn output(
        &self,
        img: Option<RgbaImage>,
        window: Option<&WindowInfo>,
        plan: Plan,
        grid: bool,
    ) -> Result<(Option<String>, Option<String>, Option<ImageInfo>)> {
        let Some(img) = img else {
            return Ok((None, None, None));
        };
        let start = Instant::now();
        let engine = self.clone();
        let (mime, data, mut info) = tokio::task::spawn_blocking(move || {
            engine.record_flight_frame(&img);
            plan.encode(img, grid)
        })
        .await??;
        if let Ok(Some((w, h))) = NATIVE.try_with(|cell| cell.get()) {
            info.original_width = Some(w);
            info.original_height = Some(h);
        }
        phase("encode", start);
        let _ = METRICS.try_with(|m| m.borrow_mut().image_info = Some(info.clone()));
        *self.frame.write() = Some(Frame {
            info: info.clone(),
            requires_id: plan.region.is_some()
                || info.region[2] != info.width
                || info.region[3] != info.height,
            target: key(window),
        });
        Ok((Some(mime), Some(data), Some(info)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn crop_map_and_native_png() -> Result<()> {
        let plan = Plan::new(
            Default::default(),
            ImageOptions {
                profile: Some(Profile::Original),
                region: Some([20, 10, 40, 80]),
                max_dimension: Some(40),
                ..Default::default()
            },
            None,
        )?;
        let (mime, data, i) = plan.encode(RgbaImage::new(100, 100), true)?;
        assert_eq!(mime, "image/png");
        assert_eq!((i.width, i.height), (20, 40));
        assert_eq!(
            base64::engine::general_purpose::STANDARD
                .decode(data)?
                .len(),
            i.bytes
        );
        let frame = Frame {
            info: i,
            requires_id: true,
            target: None,
        };
        let mut a = [GuiAction::Move { x: 10, y: 20 }];
        frame.map(&mut a)?;
        assert!(matches!(a[0], GuiAction::Move { x: 40, y: 50 }));
        assert!(frame.map(&mut [GuiAction::Move { x: 20, y: 0 }]).is_err());
        Ok(())
    }
    #[test]
    fn automatic_resize_requires_explicit_profile() -> Result<()> {
        let cfg = Performance {
            target_kib: 16,
            ..Default::default()
        };
        let img = RgbaImage::from_fn(1440, 100, |x, y| {
            Rgba([(x * y) as u8, (x ^ y) as u8, (x + y) as u8, 255])
        });
        let (_, _, legacy) =
            Plan::new(cfg, Default::default(), None)?.encode(img.clone(), false)?;
        let (_, _, auto) = Plan::new(
            cfg,
            ImageOptions {
                profile: Some(Profile::Auto),
                ..Default::default()
            },
            None,
        )?
        .encode(img, false)?;
        assert_eq!(legacy.width, 1440);
        assert_eq!(auto.width, 1296);
        Ok(())
    }
    #[test]
    fn bounded_quality_and_profiles() -> Result<()> {
        let cfg = Performance {
            target_kib: 16,
            ..Default::default()
        };
        let img = RgbaImage::from_fn(400, 400, |x, y| {
            Rgba([(x * y) as u8, (x ^ y) as u8, (x + y) as u8, 255])
        });
        let (_, _, info) = Plan::new(cfg, Default::default(), None)?.encode(img, false)?;
        assert_eq!(info.quality, Some(75));
        let cfg = Performance {
            allow_hd: false,
            ..cfg
        };
        assert!(Plan::new(
            cfg,
            ImageOptions {
                profile: Some(Profile::Original),
                ..Default::default()
            },
            None
        )
        .is_err());
        assert_eq!(
            Plan::new(cfg, Default::default(), Some(0))?.capture_edge(),
            1600
        );
        Ok(())
    }
}
