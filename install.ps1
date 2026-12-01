# pqTERM - instalacja kliencka bez okna SmartScreen.
# Pobiera instalator przez PowerShell (bez Mark-of-the-Web), usuwa znacznik MOTW
# i uruchamia cicha instalacje. Uzycie:
#   irm https://raw.githubusercontent.com/xwaytheory/pqTERM/main/install.ps1 | iex
# Parametry (opcjonalne): -Dir <katalog> -NoRun
# Uwaga: plik jest celowo bez polskich znakow - Windows PowerShell 5.1 czyta .ps1
# bez BOM jako ANSI i diakrytyki potrafia rozwalic parser.
param(
  [string]$Dir = (Join-Path $env:USERPROFILE 'pqTERM'),
  [switch]$NoRun
)
$ErrorActionPreference = 'Stop'
# Stara kopia z gita w tym katalogu przelaczylaby `pqterm update` na tryb gitowy
# (ff-merge + npm run build w spakowanej aplikacji) - dlatego odmawiamy.
if (Test-Path (Join-Path $Dir '.git')) {
  throw "$Dir to kopia z gita (instalacja sprzed 1.9.3). Usun ja albo podaj inny -Dir, np. -Dir C:\Apps\pqTERM. Profil w %AppData%\pqTERM-pr zostaje bez zmian."
}
$api = 'https://api.github.com/repos/xwaytheory/pqTERM/releases/latest'
$release = Invoke-RestMethod -Uri $api -Headers @{ 'user-agent' = 'pqTERM-install' }
$asset = $release.assets | Where-Object { $_.name -like 'pqTERM-Setup-*.exe' } | Select-Object -First 1
if (-not $asset) { throw 'najnowsze wydanie nie ma instalatora pqTERM-Setup-*.exe' }
$file = Join-Path $env:TEMP $asset.name
Write-Host "[pqterm] $($release.tag_name) -> $file"
Invoke-WebRequest -Uri $asset.browser_download_url -OutFile $file -UseBasicParsing
Unblock-File -Path $file
if ($NoRun) {
  Write-Host '[pqterm] pobrane i odblokowane (-NoRun: instalacji nie uruchamiam)'
  return
}
Write-Host "[pqterm] instaluje w $Dir (chwile to potrwa)"
Start-Process -FilePath $file -ArgumentList '/S', "/D=$Dir" -Wait
$exe = Join-Path $Dir 'pqterm.exe'
if (-not (Test-Path $exe)) { throw "po instalacji brak $exe" }
Remove-Item $file -Force -ErrorAction SilentlyContinue
Write-Host '[pqterm] gotowe - uruchamiam pqTERM'
Start-Process -FilePath $exe
