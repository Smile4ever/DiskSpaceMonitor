// Puts rclone where Tauri takes it into the packages. Usage: npm run rclone
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { inflateRawSync } from 'node:zlib';

const VERSION = '1.76.1';
// From https://downloads.rclone.org/v<version>/SHA256SUMS
const SYSTEMS = {
  'win32-x64': ['windows-amd64', 'x86_64-pc-windows-msvc.exe', 'dd427474e0cdb8bf1461c742340c893f153ec7bede92e5c1c80659248ec1dfa8'],
  'win32-arm64': ['windows-arm64', 'aarch64-pc-windows-msvc.exe', '66b5f01604aa913284689a6b0c1111523c4d8317d47650232cf995a9fe50f805'],
  'darwin-x64': ['osx-amd64', 'x86_64-apple-darwin', 'e87e6578a46f1f4fc6c47f06cc998b738c6ef4499ead8409f1a85fef63386213'],
  'darwin-arm64': ['osx-arm64', 'aarch64-apple-darwin', 'f8a11796fca19cf93e8f2ea9975c63ce976b48975af3f3ccf734441479eac292'],
  'linux-x64': ['linux-amd64', 'x86_64-unknown-linux-gnu', '76e009a1d5d9325eeec3f9e0f6140c48f7b06a8cc66cec4d8ce8f1024ffa6c31'],
  'linux-arm64': ['linux-arm64', 'aarch64-unknown-linux-gnu', '3eef4b7ed3f71f9d8c37ab63939caafb35f61441819bb91c53b4ce5c1181c698']
};

const folder = new URL('src-tauri/binaries/', import.meta.url);
const place = (target) => new URL(`disk-space-monitor-rclone-${target}`, folder);
const versionFile = new URL('version.txt', folder);

/** The program out of the zip file, found through the list at the end of it. */
function unpack(zip) {
  const end = zip.lastIndexOf(Buffer.from('PK\x05\x06', 'latin1'));
  let at = zip.readUInt32LE(end + 16);
  for (let left = zip.readUInt16LE(end + 10); left; left--) {
    const [name, extra, comment] = [28, 30, 32].map((o) => zip.readUInt16LE(at + o));
    if (/\/rclone(\.exe)?$/.test(zip.toString('utf8', at + 46, at + 46 + name))) {
      const file = zip.readUInt32LE(at + 42);
      const start = file + 30 + zip.readUInt16LE(file + 26) + zip.readUInt16LE(file + 28);
      const data = zip.subarray(start, start + zip.readUInt32LE(at + 20));
      return zip.readUInt16LE(at + 10) === 0 ? data : inflateRawSync(data);
    }
    at += 46 + name + extra + comment;
  }
  throw new Error('rclone is not in the download');
}

// The app for macOS is for both kinds of Mac.
const mac = process.platform === 'darwin';
const wanted = mac ? ['darwin-x64', 'darwin-arm64'] : [`${process.platform}-${process.arch}`];
if (!SYSTEMS[wanted[0]]) throw new Error(`No rclone for ${wanted[0]}`);
const targets = wanted.map((w) => SYSTEMS[w][1]);
const all = mac ? [...targets, 'universal-apple-darwin'] : targets;

const present = existsSync(versionFile) && readFileSync(versionFile, 'utf8') === VERSION;
if (!present || !all.every((t) => existsSync(place(t)))) {
  mkdirSync(folder, { recursive: true });
  for (const [system, target, sum] of wanted.map((w) => SYSTEMS[w])) {
    const url = `https://downloads.rclone.org/v${VERSION}/rclone-v${VERSION}-${system}.zip`;
    const answer = await fetch(url);
    if (!answer.ok) throw new Error(`${url}: ${answer.status}`);
    const zip = Buffer.from(await answer.arrayBuffer());
    if (createHash('sha256').update(zip).digest('hex') !== sum) throw new Error(`${url} has another checksum than expected`);
    writeFileSync(place(target), unpack(zip), { mode: 0o755 });
  }
  if (mac) execFileSync('lipo', ['-create', ...targets.map((t) => place(t).pathname), '-output', place(all.at(-1)).pathname]);
  writeFileSync(versionFile, VERSION);
  console.log(`rclone ${VERSION} is ready`);
}
