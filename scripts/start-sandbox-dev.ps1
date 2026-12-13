[CmdletBinding()]
param(
    [switch]$PrepareSandbox,
    [switch]$InsideSandbox,
    [string]$RunId
)

$ErrorActionPreference = 'Stop'
$boxName = 'Celestial_Automation'
$repo = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))
$sandboxie = Join-Path $env:ProgramFiles 'Sandboxie-Plus'
$start = Join-Path $sandboxie 'Start.exe'
$iniPath = Join-Path $env:WINDIR 'Sandboxie.ini'
$stateDir = Join-Path $repo '.claude\tauri-mcp'
$descriptorPath = Join-Path $stateDir 'run.json'

function Protect-LocalDirectory([string]$Path) {
    [void][IO.Directory]::CreateDirectory($Path)
    $acl = [IO.Directory]::GetAccessControl($Path, [Security.AccessControl.AccessControlSections]::Access)
    $acl.SetAccessRuleProtection($true, $false)
    foreach ($rule in @($acl.Access)) {
        [void]$acl.RemoveAccessRuleSpecific($rule)
    }
    $identity = [Security.Principal.WindowsIdentity]::GetCurrent().User
    foreach ($sid in @($identity, (New-Object Security.Principal.SecurityIdentifier('S-1-5-18')))) {
        $rule = New-Object Security.AccessControl.FileSystemAccessRule($sid, 'FullControl', 'ContainerInherit,ObjectInherit', 'None', 'Allow')
        $acl.AddAccessRule($rule)
    }
    [IO.Directory]::SetAccessControl($Path, $acl)
}

function Get-BytesHash([byte[]]$Bytes) {
    $sha = [Security.Cryptography.SHA256]::Create()
    try { return [Convert]::ToBase64String($sha.ComputeHash($Bytes)) }
    finally { $sha.Dispose() }
}

function Read-IniSnapshot {
    $bytes = [IO.File]::ReadAllBytes($iniPath)
    $encoding = New-Object Text.UTF8Encoding($false, $true)
    $offset = 0
    if ($bytes.Length -ge 2 -and $bytes[0] -eq 255 -and $bytes[1] -eq 254) {
        $encoding = [Text.Encoding]::Unicode
        $offset = 2
    } elseif ($bytes.Length -ge 2 -and $bytes[0] -eq 254 -and $bytes[1] -eq 255) {
        $encoding = [Text.Encoding]::BigEndianUnicode
        $offset = 2
    } elseif ($bytes.Length -ge 3 -and $bytes[0] -eq 239 -and $bytes[1] -eq 187 -and $bytes[2] -eq 191) {
        $offset = 3
    }
    return @{ Bytes = $bytes; Hash = (Get-BytesHash $bytes); Encoding = $encoding; Text = $encoding.GetString($bytes, $offset, $bytes.Length - $offset) }
}

function Get-BoxSection([string]$Text, [string]$Name) {
    $pattern = '(?ms)^\[' + [regex]::Escape($Name) + '\][^\r\n]*\r?\n(?<body>.*?)(?=^\[|\z)'
    return [regex]::Match($Text, $pattern)
}

function Confirm-ResourceRules([string]$Body) {
    $expected = @(
        ('OpenFilePath=' + $repo),
        ('WriteFilePath=' + (Join-Path $env:USERPROFILE 'Minecraft\Modrinth')),
        ('WriteFilePath=' + (Join-Path $env:USERPROFILE 'Minecraft\Modrinth\*')),
        ('WriteFilePath=' + (Join-Path $env:APPDATA 'CelestialLauncher - dev')),
        ('WriteFilePath=' + (Join-Path $env:APPDATA 'CelestialLauncher - dev\*'))
    )
    $lines = @($Body -split '\r?\n' | Where-Object { $_ -match '^(OpenFilePath|WriteFilePath)=' })
    if ($lines.Count -ne $expected.Count) { throw 'Unexpected sandbox resource rules; inspect the configuration before continuing.' }
    foreach ($line in $expected) {
        if ($lines -notcontains $line) { throw 'Sandbox resource rules differ from the approved directories.' }
    }
    if ($Body -notmatch '(?m)^Enabled=y\r?$' -or $Body -notmatch '(?m)^AutoRecover=n\r?$') {
        throw 'The automation sandbox must be enabled with AutoRecover disabled.'
    }
}

if (!(Test-Path -LiteralPath $start -PathType Leaf)) { throw 'Sandboxie-Plus Start.exe was not found.' }

if ($PrepareSandbox) {
    if ($InsideSandbox) { throw 'Sandbox preparation must run outside the sandbox.' }
    $snapshot = Read-IniSnapshot
    $source = Get-BoxSection $snapshot.Text 'Celestial_test'
    if (!$source.Success) { throw 'Celestial_test is missing; no configuration was changed.' }
    $body = $source.Groups['body'].Value.TrimEnd()
    $body = [regex]::Replace($body, '(?m)^BoxAlias=.*$', 'BoxAlias=Celestial Automation')
    $body = [regex]::Replace($body, '(?m)^AutoRecover=.*$', 'AutoRecover=n')
    Confirm-ResourceRules $body
    $existing = Get-BoxSection $snapshot.Text $boxName
    if ($existing.Success) {
        if ($existing.Groups['body'].Value.TrimEnd() -ne $body) { throw 'Celestial_Automation already exists with different settings; nothing was overwritten.' }
        Write-Host 'Celestial_Automation already matches the approved configuration.'
        exit 0
    }
    Protect-LocalDirectory $stateDir
    $backupDir = Join-Path $stateDir 'backups'
    Protect-LocalDirectory $backupDir
    $stamp = [DateTime]::UtcNow.ToString('yyyyMMddTHHmmssfffffffZ')
    $backup = Join-Path $backupDir ('Sandboxie-' + $stamp + '.ini')
    [IO.File]::WriteAllBytes($backup, $snapshot.Bytes)
    $addition = "`r`n`r`n[$boxName]`r`n" + $body + "`r`n"
    $extra = $snapshot.Encoding.GetBytes($addition)
    $stream = [IO.File]::Open($iniPath, [IO.FileMode]::Open, [IO.FileAccess]::ReadWrite, [IO.FileShare]::Read)
    try {
        $current = New-Object byte[] $stream.Length
        $read = 0
        while ($read -lt $current.Length) {
            $count = $stream.Read($current, $read, $current.Length - $read)
            if ($count -eq 0) { throw 'Could not re-read Sandboxie.ini.' }
            $read += $count
        }
        if ((Get-BytesHash $current) -ne $snapshot.Hash) { throw 'Sandboxie.ini changed concurrently; nothing was appended.' }
        [void]$stream.Seek(0, [IO.SeekOrigin]::End)
        $stream.Write($extra, 0, $extra.Length)
        $stream.Flush($true)
    } finally { $stream.Dispose() }
    $after = Read-IniSnapshot
    $prefix = New-Object byte[] $snapshot.Bytes.Length
    [Array]::Copy($after.Bytes, $prefix, $prefix.Length)
    if ((Get-BytesHash $prefix) -ne $snapshot.Hash) { throw 'Original configuration verification failed; inspect the preserved backup.' }
    Confirm-ResourceRules (Get-BoxSection $after.Text $boxName).Groups['body'].Value
    & $start /reload
    if ($LASTEXITCODE -ne 0) { throw 'Sandboxie reload failed; the new section remains on disk.' }
    Write-Host ('Created Celestial_Automation. Original configuration backup: ' + $backup)
    exit 0
}

if ($InsideSandbox) {
    Add-Type -TypeDefinition @'
using System;
using System.Text;
using System.Runtime.InteropServices;
public static class SandboxIdentity {
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode)]
    public static extern IntPtr GetModuleHandle(string name);
    [DllImport("SbieDll.dll", CallingConvention = CallingConvention.StdCall, CharSet = CharSet.Unicode)]
    public static extern int SbieApi_QueryProcess(IntPtr pid, StringBuilder box, IntPtr image, IntPtr sid, IntPtr session);
}
'@
    if ([SandboxIdentity]::GetModuleHandle('SbieDll.dll') -eq [IntPtr]::Zero) { throw 'Refusing to run dev outside Sandboxie.' }
    $box = New-Object Text.StringBuilder 128
    $result = [SandboxIdentity]::SbieApi_QueryProcess([IntPtr]$PID, $box, [IntPtr]::Zero, [IntPtr]::Zero, [IntPtr]::Zero)
    if ($result -ne 0 -or $box.ToString() -cne $boxName) { throw 'Refusing to run dev in an unexpected sandbox.' }
    $run = Get-Content -LiteralPath $descriptorPath -Raw -Encoding UTF8 | ConvertFrom-Json
    if ($run.runId -cne $RunId -or $run.box -cne $boxName -or $run.repoPath -ine $repo -or $run.port -ne 9323 -or $run.host -cne '127.0.0.1') { throw 'Automation run descriptor mismatch.' }
    $base = Join-Path $env:APPDATA 'CelestialLauncher - dev\Automation'
    $expected = @{
        settingsDir = Join-Path $base 'settings'
        backupDir = Join-Path $base 'backups'
        webviewDir = Join-Path $base 'webview'
        gameDir = Join-Path $env:USERPROFILE 'Minecraft\Modrinth\Automation'
    }
    foreach ($key in $expected.Keys) {
        if ($run.$key -ine $expected[$key]) { throw 'Automation data directory mismatch.' }
    }
    if ($run.identifier -cne 'CelestialLauncher.Automation' -or $run.token -cnotmatch '^[0-9a-f]{64}$') { throw 'Invalid automation identity or token.' }
    $env:CELESTIAL_AUTOMATION = '1'
    $env:CELESTIAL_MCP_RUN_ID = $run.runId
    $env:CELESTIAL_MCP_TOKEN = $run.token
    $env:CELESTIAL_MCP_PORT = '9323'
    $env:THESEUS_CONFIG_DIR = $run.settingsDir
    $env:THESEUS_DB_BACKUP_DIR = $run.backupDir
    $env:CELESTIAL_AUTOMATION_GAME_DIR = $run.gameDir
    $env:WEBVIEW2_USER_DATA_FOLDER = $run.webviewDir
    $env:CARGO_BUILD_BUILD_DIR = Join-Path $repo 'target'
    $env:CARGO_TARGET_DIR = Join-Path $repo 'target\automation'
    foreach ($path in @($run.settingsDir, $run.backupDir, $run.gameDir, $run.webviewDir)) { [void][IO.Directory]::CreateDirectory($path) }
    Push-Location $repo
    try {
        & pnpm --filter '@modrinth/app' exec tauri dev --features export-app-events,test-mcp --config tauri.mcp.conf.json
        exit $LASTEXITCODE
    } finally { Pop-Location }
}

$mutexKey = (Get-BytesHash ([Text.Encoding]::UTF8.GetBytes($repo.ToLowerInvariant()))).Replace('/', '_').Replace('+', '-').TrimEnd('=')
$launchMutex = New-Object Threading.Mutex($false, ('Local\CelestialAutomation-' + $mutexKey))
$ownsMutex = $false
try {
    try { $ownsMutex = $launchMutex.WaitOne(0) }
    catch [Threading.AbandonedMutexException] { $ownsMutex = $true }
    if (!$ownsMutex) { throw 'An automation launch is already in progress for this repository.' }

$snapshot = Read-IniSnapshot
$section = Get-BoxSection $snapshot.Text $boxName
if (!$section.Success) { throw 'Run this script with -PrepareSandbox first.' }
Confirm-ResourceRules $section.Groups['body'].Value
foreach ($port in @(9323, 8064)) {
    $listener = [Net.Sockets.TcpListener]::new([Net.IPAddress]::Loopback, $port)
    $listener.ExclusiveAddressUse = $true
    try { $listener.Start() } finally { $listener.Stop() }
}
if (Test-Path -LiteralPath $descriptorPath) {
    $previous = Get-Content -LiteralPath $descriptorPath -Raw -Encoding UTF8 | ConvertFrom-Json
    if ($previous.launcherPid -and (Get-Process -Id $previous.launcherPid -ErrorAction SilentlyContinue)) { throw 'An automation launcher is still running; stop that run before starting another.' }
}
Protect-LocalDirectory $stateDir
$settingsBase = Join-Path $env:APPDATA 'CelestialLauncher - dev\Automation'
$random = New-Object byte[] 32
$rng = [Security.Cryptography.RandomNumberGenerator]::Create()
try { $rng.GetBytes($random) } finally { $rng.Dispose() }
$run = [ordered]@{
    runId = [guid]::NewGuid().ToString()
    token = ([BitConverter]::ToString($random)).Replace('-', '').ToLowerInvariant()
    port = 9323
    host = '127.0.0.1'
    box = $boxName
    identifier = 'CelestialLauncher.Automation'
    settingsDir = Join-Path $settingsBase 'settings'
    gameDir = Join-Path $env:USERPROFILE 'Minecraft\Modrinth\Automation'
    backupDir = Join-Path $settingsBase 'backups'
    webviewDir = Join-Path $settingsBase 'webview'
    repoPath = $repo
    startedAt = [DateTime]::UtcNow.ToString('o')
    launcherPid = $PID
}
$temporary = Join-Path $stateDir ('run-' + $run.runId + '.tmp')
[IO.File]::WriteAllText($temporary, ($run | ConvertTo-Json), (New-Object Text.UTF8Encoding($false)))
Move-Item -LiteralPath $temporary -Destination $descriptorPath -Force
Write-Host 'Starting dev in Celestial_Automation; no release/build command is run.'
$arguments = @(('/box:' + $boxName), '/wait', 'powershell.exe', '-NoProfile', '-ExecutionPolicy', 'RemoteSigned', '-File', ('"' + $PSCommandPath + '"'), '-InsideSandbox', '-RunId', $run.runId)
$sandboxProcess = Start-Process -FilePath $start -ArgumentList $arguments -Wait -PassThru
exit $sandboxProcess.ExitCode
} finally {
    if ($ownsMutex) { $launchMutex.ReleaseMutex() }
    $launchMutex.Dispose()
}
