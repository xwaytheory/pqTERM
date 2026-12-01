// electron-builder afterPack: podpisuje spakowany pqterm.exe, zanim NSIS włoży go do instalatora.
const { join } = require('path')
const { sign } = require('./selfsign.cjs')

module.exports = async function afterPack(context) {
  const exe = join(context.appOutDir, 'pqterm.exe')
  sign(exe)
  console.log(`[pqsign] afterPack ${exe}`)
}
