// electron-builder afterAllArtifactBuild: podpisuje gotowy instalator (i MSI, jeśli powstanie).
const { sign } = require('./selfsign.cjs')

module.exports = async function afterAllArtifactBuild(buildResult) {
  const exes = (buildResult?.artifactPaths || []).filter((p) => /\.exe$/i.test(p))
  if (exes.length) sign(exes)
  console.log(`[pqsign] afterAllArtifactBuild ${exes.length} plik(ów)`)
  return []
}
