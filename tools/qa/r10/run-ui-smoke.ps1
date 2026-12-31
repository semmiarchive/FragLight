param(
    [Parameter(Mandatory=$true)][string]$Exe,
    [string]$Data
)
$ErrorActionPreference='Stop'
$root=(Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..\..\..')).Path
$exePath=(Resolve-Path -LiteralPath $Exe).Path
if (-not $exePath.StartsWith($root + '\',[System.StringComparison]::OrdinalIgnoreCase) -or -not $exePath.EndsWith('.exe',[System.StringComparison]::OrdinalIgnoreCase)) {throw 'Use the approved R10 build inside its project checkout, not a random EXE.'}
$temp=(Resolve-Path -LiteralPath ([IO.Path]::GetTempPath())).Path.TrimEnd('\')
if([string]::IsNullOrWhiteSpace($Data)){
   $Data=Join-Path $temp ("fraglight-r10-ui-smoke-"+[Guid]::NewGuid().ToString('N'))
   New-Item -ItemType Directory -Path $Data | Out-Null
   $inputs=Join-Path $Data 'fixture-inputs'
   New-Item -ItemType Directory -Path $inputs | Out-Null
   $enc=New-Object System.Text.UTF8Encoding($false)
   [IO.File]::WriteAllText((Join-Path $Data '.fraglight-r10-ui-qa'),'isolated only',$enc)
   $settings=@{
     migrated=$true; setup_done=$true; lobby_mem=$false; lang='ru'; gpu='auto'
     paths=@{hlae=(Join-Path $Data 'unused-hlae.exe');cs2=(Join-Path $Data 'unused-cs2.exe');out=(Join-Path $Data 'unused-output')}
   } | ConvertTo-Json -Depth 4
   [IO.File]::WriteAllText((Join-Path $Data 'settings.json'),$settings,$enc)
   [IO.File]::WriteAllText((Join-Path $Data 'archive.json'),'[]',$enc)
   [IO.File]::WriteAllText((Join-Path $Data 'reel.json'),'[]',$enc)
   [IO.File]::WriteAllText((Join-Path $Data 'clip.json'),'{"fx":{"rtx":false,"ultra":false,"potato":false},"fps":60,"resId":"2560x1440"}',$enc)
   $valid='Techniques=Lightroom@qUINT_lightroom.fx'+[Environment]::NewLine+'[qUINT_lightroom.fx]'+[Environment]::NewLine+'LIGHTROOM_GLOBAL_CONTRAST=0.1'+[Environment]::NewLine
   [IO.File]::WriteAllText((Join-Path $inputs 'Original sample.ini'),$valid,$enc)
   [IO.File]::WriteAllText((Join-Path $inputs 'Invalid sample.ini'),'This is not a valid preset.',$enc)
}
$Data=(Resolve-Path -LiteralPath $Data).Path
if(-not $Data.StartsWith($temp+'\',[StringComparison]::OrdinalIgnoreCase) -or -not (Split-Path -Leaf $Data).StartsWith('fraglight-r10-ui-smoke-') -or -not (Test-Path -LiteralPath (Join-Path $Data '.fraglight-r10-ui-qa') -PathType Leaf)){throw 'Invalid UI QA data path'}
$vars=@('CLIPFORGE_DATA','CLIPFORGE_LANG','CLIPFORGE_SNAP','CLIPFORGE_OPEN','CLIPFORGE_TAB','CLIPFORGE_STEP')
$prior=@{}
foreach($key in $vars){$prior[$key]=[Environment]::GetEnvironmentVariable($key,'Process')}
try{
    [Environment]::SetEnvironmentVariable('CLIPFORGE_DATA',$Data,'Process')
    [Environment]::SetEnvironmentVariable('CLIPFORGE_LANG','ru','Process')
    foreach($key in @('CLIPFORGE_SNAP','CLIPFORGE_OPEN','CLIPFORGE_TAB','CLIPFORGE_STEP')){[Environment]::SetEnvironmentVariable($key,$null,'Process')}
    [PSCustomObject]@{data=$Data;valid=(Join-Path $Data 'fixture-inputs\Original sample.ini');invalid=(Join-Path $Data 'fixture-inputs\Invalid sample.ini');validHash=(Get-FileHash -LiteralPath (Join-Path $Data 'fixture-inputs\Original sample.ini') -Algorithm SHA256).Hash;invalidHash=(Get-FileHash -LiteralPath (Join-Path $Data 'fixture-inputs\Invalid sample.ini') -Algorithm SHA256).Hash} | ConvertTo-Json -Compress
    # Keep the executor job alive so the GUI child is not cleaned up early.
    $p=Start-Process -FilePath $exePath -ArgumentList '--smoke-ui' -WorkingDirectory $Data -WindowStyle Normal -PassThru -Wait
    Write-Output "Smoke exit: $($p.ExitCode)"
    if($p.ExitCode -ne 0){throw "UI smoke failed ($($p.ExitCode))"}
}
finally{
    foreach($key in $vars){[Environment]::SetEnvironmentVariable($key,$prior[$key],'Process')}
}
