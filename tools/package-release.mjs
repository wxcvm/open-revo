import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { copyFileSync, mkdirSync, readFileSync, writeFileSync, statSync } from 'node:fs';
import { resolve } from 'node:path';
import assert from 'node:assert/strict';

const read = file => JSON.parse(readFileSync(file, 'utf8'));
const { version, productName } = read('src-tauri/tauri.conf.json');
assert.equal(read('package.json').version, version);
const tag = 'v' + version;
if (process.env.GITHUB_REF_TYPE === 'tag') assert.equal(process.env.GITHUB_REF_NAME, tag);
const git = (...args) => execFileSync('git', args, { encoding: 'utf8' }).trim();
const commit = git('rev-parse', 'HEAD');
const release = resolve('src-tauri/target/release');
const out = resolve('dist_release', tag + '-' + git('rev-parse', '--short', 'HEAD'));
const binary = readFileSync(resolve(release, 'open-revo.exe'));
for (const stamp of [version, git('rev-parse', '--short', 'HEAD')]) {
  assert.ok(binary.includes(Buffer.from(stamp)), 'application build missing ' + stamp);
}
mkdirSync('dist_release', { recursive: true });
mkdirSync(out, {recursive:true});
const exe = 'open-revo.exe';
const setup = productName + '-' + tag + '-x64-Setup.exe';
const portable = productName + '-' + tag + '-portable.7z';
copyFileSync(resolve(release, exe), resolve(out, exe));
copyFileSync(resolve(release, 'bundle/nsis', productName + '_' + version + '_x64-setup.exe'), resolve(out, setup));
execFileSync('7z', ['a', '-t7z', '-mx=9', portable, exe], {cwd: out, stdio: 'inherit'});
execFileSync('7z', ['t', portable], {cwd: out, stdio: 'inherit'});
const hash = file => createHash('sha256').update(readFileSync(file)).digest('hex');
for (const file of [exe, 'openrevo-hardware.exe']) {
  const bundled = execFileSync('7z', ['x', '-so', setup, file], {cwd: out, maxBuffer: 96 * 1024 ** 2});
  const expected = readFileSync(resolve(release, file));
  if (file === exe && !expected.equals(bundled)) {
    // Tauri marks the NSIS copy and restores the standalone file after bundling.
    const marker = 'BUNDLE_TYPE_VAR_UNK';
    const offset = expected.indexOf(marker);
    assert.ok(offset >= 0 && expected.lastIndexOf(marker) === offset);
    expected.write('BUNDLE_TYPE_VAR_NSS', offset, 'ascii');
  }
  assert.ok(expected.equals(bundled), 'Unexpected NSIS payload: ' + file);
  if (process.env.GITHUB_OUTPUT) {
    const key = file === exe ? 'app_hash' : 'service_hash';
    writeFileSync(process.env.GITHUB_OUTPUT, key + '=' + createHash('sha256').update(bundled).digest('hex') + '\n', {flag:'a'});
  }
}
const assets = {};
for (const [kind, filename] of Object.entries({binary_only: exe, installer: setup, portable})) {
  const file = resolve(out, filename);
  assets[kind] = {filename, size: statSync(file).size, sha256: hash(file),
    sources: {github: 'https://github.com/wxcvm/open-revo/releases/download/' + tag + '/' + filename}};
}
const manifest = {version, commit, tag, display_version: tag, pub_date: new Date().toISOString(),
  build_timestamp: Math.floor(Date.now()/1000), notes: readFileSync('docs/release-notes.md', 'utf8'), assets};
writeFileSync(resolve(out,'latest.json'), JSON.stringify(manifest,null,2) + '\n');
const checksums = [exe, portable, setup, 'latest.json'].map(file => hash(resolve(out,file)) + '  ' + file).join('\n') + '\n';
writeFileSync(resolve(out,'checksums.txt'),checksums);
console.log(out,checksums);
if (process.env.GITHUB_OUTPUT) {
  writeFileSync(process.env.GITHUB_OUTPUT, 'tag_name=' + tag + '\nfolder=' + out.replaceAll('\\','/') + '\n', {flag:'a'});
}
