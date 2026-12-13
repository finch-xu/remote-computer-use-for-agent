import { readFileSync, readdirSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';

const [, , root, tag] = process.argv;
const version = tag.slice(1);
const platforms = {};
for (const [type, extension] of [['nsis', '.exe'], ['msi', '.msi']]) {
  const dir = join(root, type);
  const files = readdirSync(dir).filter(name => name.endsWith(extension));
  if (files.length !== 1) throw new Error(`Expected one ${type} installer`);
  const [name] = files;
  const signature = readFileSync(join(dir, name + '.sig'), 'utf8').trim();
  const fields = Buffer.from(signature, 'base64').toString().split(/[\t\r\n]/);
  if (!fields.includes('version:' + version)) {
    throw new Error(`Missing or incorrect signed version for ${name}`);
  }
  const url = `https://github.com/${process.env.GITHUB_REPOSITORY}/releases/download/${tag}/${encodeURIComponent(name)}`;
  platforms['windows-x86_64-' + type] = { signature, url };
}
writeFileSync('release-assets/latest.json', JSON.stringify({ version, platforms }, null, 2));
