import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "./locales/en.json";
import zhCN from "./locales/zh-CN.json";

export const LANGUAGE_STORAGE_KEY = "rcua_language";
export type SupportedLanguage = "en" | "zh-CN";

export function normalizeLanguage(raw?: string | null): SupportedLanguage {
  if (!raw) return "en";
  return raw.toLowerCase().startsWith("zh") ? "zh-CN" : "en";
}

const initialLanguage: SupportedLanguage =
  typeof window !== "undefined"
    ? normalizeLanguage(localStorage.getItem(LANGUAGE_STORAGE_KEY))
    : "en";

i18n.use(initReactI18next).init({
  resources: {
    en: { translation: en },
    "zh-CN": { translation: zhCN },
  },
  lng: initialLanguage,
  fallbackLng: "en",
  interpolation: {
    escapeValue: false,
  },
});

export default i18n;
