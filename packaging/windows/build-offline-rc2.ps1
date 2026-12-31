[CmdletBinding()]
param([Parameter(Mandatory=$true)][string]$Source,
      [string]$Icon=(Join-Path $PSScriptRoot '..\..\assets\app-icon\dreamlab-pdf.ico'),
      [switch]$TestOnly)
$ErrorActionPreference='Stop'
Set-StrictMode -Version Latest
$base=(Resolve-Path -LiteralPath $PSScriptRoot).Path
$src=(Resolve-Path -LiteralPath $Source).Path
$run=Join-Path $base ('stage-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $run | Out-Null
$msi=Join-Path $run 'DreamLab-PDF-1.0-RC2.msi'
$files=[ordered]@{
  DreamExecutable='DreamLab-PDF.exe'
  UserGuide='DreamLab-Guide.md'
  MitLicense='LICENSE-MIT'
  ApacheLicense='LICENSE-APACHE'
  NoticeFile='NOTICE'
}
$short=@('DLABPDF.EXE','DLGUIDE.MD','LICMIT','LICAPACH','NOTICE')
if(!(Test-Path -LiteralPath $Icon -PathType Leaf)){throw 'Missing icon.'}
$ddf=@('.OPTION EXPLICIT','.Set CabinetNameTemplate=payload.cab','.Set DiskDirectoryTemplate=.','.Set MaxDiskSize=0','.Set MaxCabinetSize=0','.Set MaxDiskFileCount=0','.Set Cabinet=ON','.Set Compress=ON','.Set CompressionType=MSZIP','.Set UniqueFiles=ON')
foreach($id in $files.Keys) {
  $path=Join-Path $src $files[$id]
  $f=Get-Item -LiteralPath $path
  if($f.Length -le 0 -or $f.Length -gt 2147483647){throw "Invalid size $id"}
  if($path -match '[^\x20-\x7E]'){throw 'The MakeCab source path must be ASCII.'}
  $ddf+='"'+$path+'" '+$id
}
$exe=Get-Item -LiteralPath (Join-Path $src 'DreamLab-PDF.exe')
$vi=$exe.VersionInfo
$fv='{0}.{1}.{2}.{3}' -f $vi.FileMajorPart,$vi.FileMinorPart,$vi.FileBuildPart,$vi.FilePrivatePart
if($fv -eq '0.0.0.0'){$fv=$null}
function Invoke-InstallerCom ($Object,[string]$Method,[object[]]$Arguments=@(),[string]$Kind='InvokeMethod') {
  for($ix=0;$ix -lt $Arguments.Length;$ix++){if($null -ne $Arguments[$ix]){$Arguments[$ix]=$Arguments[$ix].PSObject.BaseObject}}
  $Object.GetType().InvokeMember($Method,$Kind,$null,$Object,$Arguments)
}
$wi=New-Object -ComObject WindowsInstaller.Installer
function Invoke-InstallerSql([string]$Sql,$Record=$null,[switch]$Fetch) {
  $view=Invoke-InstallerCom $db 'OpenView' @($Sql)
  try {
    if ($null -eq $Record) {[void](Invoke-InstallerCom $view 'Execute')} else {[void](Invoke-InstallerCom $view 'Execute' @($Record))}
    if ($Fetch) {(Invoke-InstallerCom $view 'Fetch')}
  } finally {[void](Invoke-InstallerCom $view 'Close'); [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($view)}
}
function New-InstallerTable([string]$Table,[string]$Definition,[string]$Primary) {
  $quoted=($Primary.Split(',')|ForEach-Object {'`'+$_+'`'}) -join ','
  $sql='CREATE TABLE `'+$Table+'` ('+$Definition+' PRIMARY KEY '+$quoted+')'
  Invoke-InstallerSql $sql
  $columns=($Definition -split ','|ForEach-Object {($_.Trim() -split ' ')[0]}) -join ','
  $tableSql[$Table]='INSERT INTO `'+$Table+'` ('+$columns+') VALUES ('+(('?' * ($Definition.Split(',').Length)).ToCharArray() -join ',')+')'
}
function Add-InstallerRow([string]$Table,[object[]]$Row) {
  $rec=Invoke-InstallerCom $wi 'CreateRecord' @($Row.Length)
  for ($i=0;$i -lt $Row.Length;$i++) {
    $val=$Row[$i]
    if($null -eq $val){continue}
    if ($val -is [IO.FileInfo]) {Invoke-InstallerCom $rec 'SetStream' @(($i+1),$val.FullName)}
    elseif ($val -is [int]) {Invoke-InstallerCom $rec 'IntegerData' @(($i+1),$val) SetProperty}
    else {Invoke-InstallerCom $rec 'StringData' @(($i+1),[string]$val) SetProperty}
  }
  Invoke-InstallerSql $tableSql[$Table] $rec
  [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($rec)
}
function New-Database {
  $tableSql=@{}
  $db=Invoke-InstallerCom $wi 'OpenDatabase' @($msi,3)
  $sum=Invoke-InstallerCom $db 'SummaryInformation' @(20) GetProperty
  $fields=@{2='Installation Database';3='DreamLab PDF 1.0 RC2';4='DreamLab';5='Installer';7='x64;1033';9=[guid]::NewGuid().ToString('B').ToUpperInvariant();14=500;15=10;18='DreamLab PDF offline build';19=2}
  foreach ($key in $fields.Keys) {Invoke-InstallerCom $sum 'Property' @($key,$fields[$key]) SetProperty}
  Invoke-InstallerCom $sum 'Persist'
  New-InstallerTable Property '`Property` CHAR(72) NOT NULL,`Value` CHAR(0) NOT NULL LOCALIZABLE' Property
  $props=[ordered]@{ProductName='DreamLab PDF 1.0 RC2';ProductVersion='1.0.0';Manufacturer='DreamLab';ProductLanguage='1033';ProductCode='{6A935DCD-3740-4F5A-9AEC-CFE1D64B8017}';UpgradeCode='{69E810C6-AF33-4EAE-BC82-76C71F91D38C}';INSTALLLEVEL='1';LIMITUI='1';ARPNOMODIFY='1';ARPPRODUCTICON='DreamLab.ico';ARPHELPLINK=$null;DefaultUIFont='DlgFont8';SecureCustomProperties='DL_OLDER'}
  foreach($key in $props.Keys){if($props[$key]){Add-InstallerRow Property @($key,$props[$key])}}
  New-InstallerTable Icon '`Name` CHAR(72) NOT NULL,`Data` OBJECT NOT NULL' Name
  Add-InstallerRow Icon @('DreamLab.ico',(Get-Item -LiteralPath $Icon))
  New-InstallerTable Directory '`Directory` CHAR(72) NOT NULL,`Directory_Parent` CHAR(72),`DefaultDir` CHAR(255) NOT NULL LOCALIZABLE' Directory
  Add-InstallerRow Directory @('TARGETDIR',$null,'SourceDir')
  Add-InstallerRow Directory @('LocalAppDataFolder','TARGETDIR','.')
  Add-InstallerRow Directory @('UserPrograms','LocalAppDataFolder','Programs')
  Add-InstallerRow Directory @('INSTALLDIR','UserPrograms','DLABPDF|DreamLab PDF')
  Add-InstallerRow Directory @('ProgramMenuFolder','TARGETDIR','.')
  New-InstallerTable Feature '`Feature` CHAR(38) NOT NULL,`Feature_Parent` CHAR(38),`Title` CHAR(64) LOCALIZABLE,`Description` CHAR(255) LOCALIZABLE,`Display` SHORT,`Level` SHORT NOT NULL,`Directory_` CHAR(72),`Attributes` SHORT NOT NULL' Feature
  Add-InstallerRow Feature @('Core',$null,'DreamLab PDF','Offline editor and Start menu shortcut',1,1,'INSTALLDIR',24)
  Add-InstallerRow Feature @('OpenWith','Core','Open With','Offer DreamLab PDF in the Open With menu',2,2,$null,8)
  New-InstallerTable Component '`Component` CHAR(72) NOT NULL,`ComponentId` CHAR(38),`Directory_` CHAR(72) NOT NULL,`Attributes` SHORT NOT NULL,`Condition` CHAR(255),`KeyPath` CHAR(72)' Component
  New-InstallerTable FeatureComponents '`Feature_` CHAR(38) NOT NULL,`Component_` CHAR(72) NOT NULL' 'Feature_,Component_'
  New-InstallerTable File '`File` CHAR(72) NOT NULL,`Component_` CHAR(72) NOT NULL,`FileName` CHAR(255) NOT NULL LOCALIZABLE,`FileSize` LONG NOT NULL,`Version` CHAR(72),`Language` CHAR(20),`Attributes` SHORT,`Sequence` SHORT NOT NULL' File
  $k=0
  foreach($id in $files.Keys){
    $name=$files[$id]
    $f=Get-Item -LiteralPath (Join-Path $src $name)
    $component='C'+$id
    Add-InstallerRow Component @($component,('{423B20D1-BC10-4F24-9F55-51C91F81710'+$k+'}'),'INSTALLDIR',256,$null,$id)
    Add-InstallerRow FeatureComponents @('Core',$component)
    $long=if($name -eq $short[$k]){$name}else{$short[$k]+'|'+$name}
    $version=if($k -eq 0){$fv}else{$null}
    Add-InstallerRow File @($id,$component,$long,[int]$f.Length,$version,$null,512,($k+1))
    $k++
  }
  New-InstallerTable Registry '`Registry` CHAR(72) NOT NULL,`Root` SHORT NOT NULL,`Key` CHAR(255) NOT NULL LOCALIZABLE,`Name` CHAR(255) LOCALIZABLE,`Value` CHAR(0) LOCALIZABLE,`Component_` CHAR(72) NOT NULL' Registry
  Add-InstallerRow Component @('Links','{A88738F7-C006-4321-B540-C05A53B05168}','INSTALLDIR',260,$null,'MenuMarker')
  Add-InstallerRow FeatureComponents @('Core','Links')
  Add-InstallerRow Registry @('MenuMarker',1,'Software\DreamLab\PDF\Setup','MenuShortcut','[ProductCode]','Links')
  Add-InstallerRow Component @('Registration','{47BD3B79-8FCC-4626-B29F-D1160854B41F}','INSTALLDIR',260,$null,'OpenCommand')
  Add-InstallerRow FeatureComponents @('OpenWith','Registration')
  Add-InstallerRow Registry @('ProgName',1,'Software\Classes\DreamLabPDF.Document',$null,'DreamLab PDF document','Registration')
  Add-InstallerRow Registry @('OpenCommand',1,'Software\Classes\DreamLabPDF.Document\shell\open\command',$null,'"[#DreamExecutable]" "%1"','Registration')
  Add-InstallerRow Registry @('DocIcon',1,'Software\Classes\DreamLabPDF.Document\DefaultIcon',$null,'"[#DreamExecutable]",0','Registration')
  Add-InstallerRow Registry @('PdfChoice',1,'Software\Classes\.pdf\OpenWithProgids','DreamLabPDF.Document','[~]','Registration')
  New-InstallerTable Shortcut '`Shortcut` CHAR(72) NOT NULL,`Directory_` CHAR(72) NOT NULL,`Name` CHAR(128) NOT NULL LOCALIZABLE,`Component_` CHAR(72) NOT NULL,`Target` CHAR(72) NOT NULL,`Arguments` CHAR(255),`Description` CHAR(255) LOCALIZABLE,`Hotkey` SHORT,`Icon_` CHAR(72),`IconIndex` SHORT,`ShowCmd` SHORT,`WkDir` CHAR(72)' Shortcut
  Add-InstallerRow Shortcut @('StartLink','ProgramMenuFolder','DLABPDF|DreamLab PDF','Links','[#DreamExecutable]',$null,'Open DreamLab PDF offline',$null,$null,$null,1,'INSTALLDIR')
  New-InstallerTable Media '`DiskId` SHORT NOT NULL,`LastSequence` SHORT NOT NULL,`DiskPrompt` CHAR(64) LOCALIZABLE,`Cabinet` CHAR(255),`VolumeLabel` CHAR(32),`Source` CHAR(72)' DiskId
  Add-InstallerRow Media @(1,$k,$null,'#payload.cab',$null,$null)
  $tableSql['_Streams']='INSERT INTO `_Streams` (`Name`,`Data`) VALUES (?,?)'
  Add-InstallerRow _Streams @('payload.cab',(Get-Item -LiteralPath (Join-Path $run 'payload.cab')))
  New-InstallerTable Upgrade '`UpgradeCode` CHAR(38) NOT NULL,`VersionMin` CHAR(20),`VersionMax` CHAR(20),`Language` CHAR(255),`Attributes` LONG NOT NULL,`Remove` CHAR(255),`ActionProperty` CHAR(72) NOT NULL' 'UpgradeCode,VersionMin,VersionMax,Language,Attributes'
  Add-InstallerRow Upgrade @($props.UpgradeCode,$null,'1.0.0',$null,513,$null,'DL_OLDER')
  New-InstallerTable InstallExecuteSequence '`Action` CHAR(72) NOT NULL,`Condition` CHAR(255),`Sequence` SHORT' Action
  $steps=[ordered]@{FindRelatedProducts=25;CostInitialize=800;FileCost=900;CostFinalize=1000;MigrateFeatureStates=1200;InstallValidate=1400;InstallInitialize=1500;RemoveExistingProducts=1510;ProcessComponents=1600;UnpublishFeatures=1800;RemoveRegistryValues=2600;RemoveShortcuts=3200;RemoveFiles=3500;RemoveFolders=3600;CreateFolders=3700;InstallFiles=4000;CreateShortcuts=4500;WriteRegistryValues=5000;RegisterUser=6000;RegisterProduct=6100;PublishFeatures=6300;PublishProduct=6400;InstallFinalize=6600}
  foreach($name in $steps.Keys){Add-InstallerRow InstallExecuteSequence @($name,$null,$steps[$name])}
  Invoke-InstallerCom $db 'Commit'
  [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($sum)
  [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($db)
}
function Test-Database {
  $db=Invoke-InstallerCom $wi 'OpenDatabase' @($msi,0)
  function Assert-Row([string]$Sql,[string]$Expected) {
    $rec=Invoke-InstallerSql $Sql -Fetch
    if($null -eq $rec){throw "Missing MSI row $Sql"}
    $value=Invoke-InstallerCom $rec 'StringData' @(1) GetProperty
    if($value -cne $Expected){throw "MSI mismatch $Sql / $value"}
  }
  Assert-Row "SELECT ``Value`` FROM ``Property`` WHERE ``Property``='ProductVersion'" '1.0.0'
  Assert-Row "SELECT ``Level`` FROM ``Feature`` WHERE ``Feature``='OpenWith'" '2'
  Assert-Row "SELECT ``Target`` FROM ``Shortcut`` WHERE ``Shortcut``='StartLink'" '[#DreamExecutable]'
  Assert-Row "SELECT ``Value`` FROM ``Registry`` WHERE ``Registry``='OpenCommand'" '"[#DreamExecutable]" "%1"'
  Assert-Row "SELECT ``Sequence`` FROM ``InstallExecuteSequence`` WHERE ``Action``='RemoveFiles'" '3500'
  Assert-Row "SELECT ``Directory_Parent`` FROM ``Directory`` WHERE ``Directory``='UserPrograms'" 'LocalAppDataFolder'
  Assert-Row "SELECT ``Cabinet`` FROM ``Media`` WHERE ``DiskId``=1" '#payload.cab'
  $stream=Invoke-InstallerSql "SELECT ``Data`` FROM ``_Streams`` WHERE ``Name``='payload.cab'" -Fetch
  $len=Invoke-InstallerCom $stream 'DataSize' @(1) GetProperty
  if($len -ne (Get-Item -LiteralPath (Join-Path $run 'payload.cab')).Length){throw 'Cabinet length mismatch.'}
  $dest=Join-Path $run 'verify'
  New-Item -ItemType Directory -Path $dest|Out-Null
  & "$env:WINDIR\System32\expand.exe" (Join-Path $run 'payload.cab') '-F:*' $dest *> (Join-Path $run 'verify.log')
  if($LASTEXITCODE -ne 0){throw 'Cabinet verification failed.'}
  foreach ($id in $files.Keys) {
    $filePath=Join-Path $src $files[$id]
    Assert-Row ("SELECT ``FileSize`` FROM ``File`` WHERE ``File``='"+$id+"'") ([string](Get-Item -LiteralPath $filePath).Length)
    if((Get-FileHash -LiteralPath $filePath).Hash -ne (Get-FileHash -LiteralPath (Join-Path $dest $id)).Hash){throw "Hash mismatch $id"}
  }
  Write-Output 'Verified Windows Installer tables, embedded cabinet length and all five payload hashes.'
}
Push-Location -LiteralPath $run
try{
  Set-Content -LiteralPath 'package.ddf' -Value $ddf -Encoding ASCII
  & "$env:WINDIR\System32\makecab.exe" /F package.ddf *> 'cabinet.log'
  if($LASTEXITCODE -ne 0){Get-Content cabinet.log -Tail 5;throw 'Cabinet build failed.'}
  New-Database
  [GC]::Collect();[GC]::WaitForPendingFinalizers()
  Test-Database
} finally {Pop-Location}
[GC]::Collect()
[GC]::WaitForPendingFinalizers()
if(!$TestOnly){Copy-Item -LiteralPath $msi -Destination (Join-Path $base 'DreamLab-PDF-1.0-RC2.msi') -Force}
$msi





