$ErrorActionPreference='Stop'
$root=(Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..\..\..')).Path
$data=Join-Path $PSScriptRoot ("r10-qa-data-"+[Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $data | Out-Null
[IO.File]::WriteAllText((Join-Path $data '.fraglight-r10-qa'),'isolated fixture; never normal user data')
$previous=$env:CLIPFORGE_DATA
$env:CLIPFORGE_DATA=$data
try {
    Push-Location $root
    try {
        cargo test --release --offline --locked -p clipforge-core --test reshade_r10_acceptance -- --test-threads=1
        if($LASTEXITCODE -ne 0){throw "R10 acceptance failed ($LASTEXITCODE)"}
    } finally {Pop-Location}
} finally {
    $env:CLIPFORGE_DATA=$previous
    Write-Output "QA fixture/log retained for review: $data"
}
