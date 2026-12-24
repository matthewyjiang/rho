// Fails when a URL the old site served has no page or redirect in docs/dist,
// or when the install scripts in dist differ from scripts/install.*.
// Resolves paths the way GitHub Pages does: `/a/` -> a/index.html,
// `/a` -> a, a.html, or a/index.html (Pages redirects `/a` to `/a/`).
import fs from 'node:fs'
import path from 'node:path'
import { fileURLToPath } from 'node:url'

const docsDir = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..')
const dist = path.join(docsDir, 'dist')
const base = '/rho/'

const isFile = (p) => fs.statSync(p, { throwIfNoEntry: false })?.isFile() ?? false

function resolves(url) {
  const rel = url.slice(base.length)
  const file = path.join(dist, rel)
  if (rel === '' || rel.endsWith('/')) return isFile(path.join(file, 'index.html'))
  return isFile(file) || isFile(`${file}.html`) || isFile(path.join(file, 'index.html'))
}

const urls = fs
  .readFileSync(path.join(docsDir, 'url-parity.txt'), 'utf8')
  .split('\n')
  .map((line) => line.trim())
  .filter((line) => line && !line.startsWith('#'))

const missing = urls.filter((url) => !url.startsWith(base) || !resolves(url))

const changedScripts = ['install.sh', 'install.ps1'].filter(
  (name) =>
    !isFile(path.join(dist, name)) ||
    !fs.readFileSync(path.join(dist, name)).equals(fs.readFileSync(path.join(docsDir, '..', 'scripts', name))),
)

for (const url of missing) console.error(`missing: ${url}`)
for (const name of changedScripts) console.error(`dist/${name} differs from scripts/${name}`)
if (missing.length || changedScripts.length) process.exit(1)
console.log(`url parity: ${urls.length} URLs resolve; install scripts match scripts/`)
