// Self-signed code signing for pqTERM builds — no CA, no cost.
// The certificate lives in Cert:\CurrentUser\My (private key never leaves the machine);
// the public .cer is exported to .pq-signing/ and travels inside the installer, where
// build/installer.nsh imports it into the user's Root + TrustedPublisher stores.
const { spawnSync } = require('child_process')
const { existsSync, mkdirSync } = require('fs')
const { join, resolve } = require('path')

const ROOT = join(__dirname, '..')
const SIGN_DIR = join(ROOT, '.pq-signing')
const CER = join(SIGN_DIR, 'pqterm-selfsigned.cer')
const SUBJECT = 'CN=pqTERM Self-Signed'

function psQuote(value) {
  return `'${String(value).replace(/'/g, "''")}'`
}

function powershell(command) {
  const r = spawnSync(
    'powershell.exe',
    ['-NoProfile', '-ExecutionPolicy', 'Bypass', '-Command', command],
    { encoding: 'utf8', windowsHide: true }
  )
  if (r.error) throw r.error
  if (r.status) throw new Error((r.stderr || r.stdout || 'powershell').trim())
  return (r.stdout || '').trim()
}

/** Tworzy certyfikat, jeśli go nie ma, i eksportuje publiczny .cer. Zwraca odcisk. */
function ensure() {
  mkdirSync(SIGN_DIR, { recursive: true })
  const out = powershell(
    [
      `$subject = ${psQuote(SUBJECT)}`,
      `$cer = ${psQuote(CER)}`,
      '$c = Get-ChildItem Cert:\\CurrentUser\\My | Where-Object { $_.Subject -eq $subject -and $_.HasPrivateKey } | Sort-Object NotAfter -Descending | Select-Object -First 1',
      'if (-not $c) {',
      "  $c = New-SelfSignedCertificate -Type CodeSigningCert -Subject $subject -KeyUsage DigitalSignature -CertStoreLocation Cert:\\CurrentUser\\My -NotAfter (Get-Date).AddYears(10) -TextExtension @('2.5.29.37={text}1.3.6.1.5.5.7.3.3')",
      '}',
      'Export-Certificate -Cert $c -FilePath $cer -Force | Out-Null',
      'Write-Output $c.Thumbprint'
    ].join('\n')
  )
  const thumbprint = out.split(/\r?\n/).map((s) => s.trim()).filter(Boolean).pop() || ''
  if (!/^[0-9A-F]{40}$/i.test(thumbprint)) throw new Error(`nie udało się ustalić odcisku certyfikatu: ${out}`)
  return { thumbprint, cer: CER }
}

/** Podpisuje pliki certyfikatem z magazynu użytkownika (SHA-256). */
function sign(files) {
  const list = (Array.isArray(files) ? files : [files]).map((f) => resolve(f)).filter((f) => existsSync(f))
  if (!list.length) throw new Error('nie ma czego podpisać')
  const { thumbprint } = ensure()
  powershell(
    [
      `$cert = Get-Item Cert:\\CurrentUser\\My\\${thumbprint}`,
      ...list.map((file) => `Set-AuthenticodeSignature -FilePath ${psQuote(file)} -Certificate $cert -HashAlgorithm SHA256 | Out-Null`),
      `Write-Output ${psQuote(list.join('|'))}`
    ].join('\n')
  )
  return list
}

/** Dodaje certyfikat do magazynów bieżącego użytkownika (Root + TrustedPublisher). */
function trust() {
  const { cer } = ensure()
  for (const store of ['Root', 'TrustedPublisher']) {
    const r = spawnSync('certutil', ['-user', '-addstore', '-f', store, cer], { encoding: 'utf8', windowsHide: true })
    if (r.status) throw new Error((r.stderr || r.stdout || `certutil ${store}`).trim())
  }
  return cer
}

/** Status podpisu pliku (Valid dopiero po dodaniu certyfikatu do Root). */
function status(file) {
  return powershell(`(Get-AuthenticodeSignature ${psQuote(resolve(file))}).Status`)
}

module.exports = { ensure, sign, trust, status, CER, SUBJECT }

if (require.main === module) {
  const [cmd, ...rest] = process.argv.slice(2)
  try {
    if (cmd === 'ensure') {
      const { thumbprint } = ensure()
      console.log(`[pqsign] ${SUBJECT} ${thumbprint}`)
    } else if (cmd === 'sign') {
      for (const file of sign(rest)) console.log(`[pqsign] podpisane ${file}`)
    } else if (cmd === 'trust') {
      console.log(`[pqsign] zaufany ${trust()}`)
    } else if (cmd === 'status') {
      for (const file of rest) console.log(`[pqsign] ${status(file)} ${file}`)
    } else {
      console.log('pqsign: ensure | sign <pliki> | trust | status <pliki>')
    }
  } catch (err) {
    console.error(`[pqsign] ${err instanceof Error ? err.message : err}`)
    process.exit(1)
  }
}
