import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { readFileSync } from 'node:fs';

// Review the upstream terms before accepting a new digest. Lucide's ISC package
// also contains Feather's MIT notice. Keep both and all bundler attributions.
const reviewed = JSON.parse(readFileSync(new URL('./licenses.json', import.meta.url)));

export function notices() {
  const lock = JSON.parse(readFileSync('package-lock.json')).packages;
  for (const family of ['manrope', 'space-grotesk']) {
    assert.equal(reviewed['@fontsource-variable/' + family]?.license, 'OFL-1.1', 'Review ' + family);
  }
  let text = readFileSync('../LICENSE', 'utf8');
  for (const [name, { license, files }] of Object.entries(reviewed)) {
    const dir = 'node_modules/' + name;
    const pkg = JSON.parse(readFileSync(dir + '/package.json'));
    assert.equal(pkg.name, name);
    assert.equal(pkg.version, lock[dir].version, 'Reinstall ' + name);
    assert.equal(pkg.license, license, 'Review license of ' + name);
    assert(Object.keys(files).length, 'Missing license files for ' + name);
    text += `\n\n${name} ${pkg.version}\n`;
    for (const [file, digest] of Object.entries(files)) {
      const data = readFileSync(dir + '/' + file);
      const hash = createHash('sha256').update(data).digest('hex');
      assert.equal(hash, digest, 'Review ' + dir + '/' + file);
      text += data.toString('utf8') + '\n';
    }
  }
  return text;
}

// Inspect emitted client chunks, including code injected by the bundlers.
// Build-only imports in the SvelteKit server do not ship on Pages.
export const checkClientLicenses = {
  name: 'check-client-licenses',
  generateBundle(_, bundle) {
    if (this.environment.name !== 'client') return;
    const seen = new Set();
    for (const chunk of Object.values(bundle)) {
      if (chunk.type !== 'chunk') continue;
      for (const id of Object.keys(chunk.modules)) {
        const parts = id.split('/node_modules/');
        if (parts.length === 1 && !id.startsWith('\0')) continue;
        const path = parts.at(-1).replace(/^\0/, '');
        const name = path.split('/').slice(0, path.startsWith('@') ? 2 : 1).join('/');
        assert(Object.hasOwn(reviewed, name), 'Review client module and update licenses.json for ' + name);
        assert(parts.length <= 2, 'Review nested dependency ' + name);
        seen.add(name);
      }
    }
    assert(seen.has('svelte') && seen.has('vite'), 'Missing client bundle evidence');
  }
};
