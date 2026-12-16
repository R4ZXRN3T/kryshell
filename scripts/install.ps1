# Installs or removes the executable under Program Files and adds it to the system PATH.
# If the shell isn't elevated, only this script is relaunched as administrator (UAC
# prompt). The build itself stays unelevated, so target/ stays user-owned.

param(
    [Parameter(Mandatory)] [string] $Executable,
    [Parameter(Mandatory)] [string] $Program,
    [string] $Source,
    [switch] $Uninstall,
# Used internally to pass the elevated process's output back to the caller.
    [string] $LogFile
)

$ErrorActionPreference = 'Stop'

function Test-Elevated
{
    $principal = [Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()
    return $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
}

function Write-Log([string] $Message)
{
    Write-Host $Message
    if ($LogFile)
    {
        Add-Content -LiteralPath $LogFile -Value $Message
    }
}

# --------------------------------------------------
# Not elevated: relaunch this script via UAC
# --------------------------------------------------

if (-not (Test-Elevated))
{
    # The elevated process starts in System32, so every path must be absolute.
    $log = [IO.Path]::GetTempFileName()
    $argList = @(
        '-NoProfile', '-ExecutionPolicy', 'Bypass',
        '-File', "`"$PSCommandPath`"",
        '-Executable', "`"$Executable`"",
        '-Program', "`"$Program`"",
        '-LogFile', "`"$log`""
    )
    if ($Source)
    {
        $argList += '-Source', "`"$( (Resolve-Path -LiteralPath $Source).Path )`""
    }
    if ($Uninstall)
    {
        $argList += '-Uninstall'
    }

    Write-Host 'Requesting administrator rights...'
    try
    {
        $proc = Start-Process powershell -Verb RunAs -WindowStyle Hidden -Wait -PassThru -ArgumentList $argList
    }
    catch
    {
        Write-Host 'Elevation was cancelled.'
        Remove-Item -LiteralPath $log -ErrorAction SilentlyContinue
        exit 1
    }

    Get-Content -LiteralPath $log | Write-Host
    Remove-Item -LiteralPath $log -ErrorAction SilentlyContinue
    exit $proc.ExitCode
}

# --------------------------------------------------
# Elevated: do the actual work
# --------------------------------------------------

# Not $env:ProgramFiles: in a 32-bit process (e.g. launched by a 32-bit make.exe)
# that points to "Program Files (x86)". ProgramW6432 is unset on 32-bit Windows.
$programFiles = if ($env:ProgramW6432)
{
    $env:ProgramW6432
}
else
{
    $env:ProgramFiles
}
$installDir = Join-Path $programFiles $Program

try
{
    if ($Uninstall)
    {
        Write-Log "Removing $installDir..."
        if (Test-Path -LiteralPath $installDir)
        {
            Remove-Item -LiteralPath $installDir -Recurse -Force
        }
    }
    else
    {
        if (-not $Source)
        {
            throw '-Source is required for installing.'
        }
        Write-Log "Copying $Executable.exe to $installDir..."
        New-Item -ItemType Directory -Force -Path $installDir | Out-Null
        Copy-Item -LiteralPath $Source -Destination (Join-Path $installDir "$Executable.exe") -Force
    }

    # Edit the registry value directly: [Environment]::Get/SetEnvironmentVariable would
    # expand entries like %SystemRoot% and save the whole PATH as a plain string.
    $key = [Microsoft.Win32.Registry]::LocalMachine.OpenSubKey(
        'SYSTEM\CurrentControlSet\Control\Session Manager\Environment', $true)
    $path = $key.GetValue('Path', '', [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
    $entries = @($path -split ';' | Where-Object { $_ -and $_.TrimEnd('\') -ne $installDir })
    if (-not $Uninstall)
    {
        $entries += $installDir
    }
    $newPath = $entries -join ';'

    if ($newPath -ne $path)
    {
        $key.SetValue('Path', $newPath, [Microsoft.Win32.RegistryValueKind]::ExpandString)
        Write-Log 'Updated system PATH.'

        # Tell running programs (Explorer, terminals) that the environment changed.
        Add-Type -Namespace Win32 -Name NativeMethods -MemberDefinition @'
[DllImport("user32.dll", CharSet = CharSet.Auto)]
public static extern IntPtr SendMessageTimeout(IntPtr hWnd, uint msg, UIntPtr wParam, string lParam,
	uint flags, uint timeout, out UIntPtr result);
'@
        $result = [UIntPtr]::Zero
        $HWND_BROADCAST = [IntPtr]0xffff; $WM_SETTINGCHANGE = 0x1A; $SMTO_ABORTIFHUNG = 0x2
        [Win32.NativeMethods]::SendMessageTimeout($HWND_BROADCAST, $WM_SETTINGCHANGE, [UIntPtr]::Zero,
            'Environment', $SMTO_ABORTIFHUNG, 5000, [ref]$result) | Out-Null
    }
    $key.Close()

    RefreshEnv
    Write-Log 'Done!'
}
catch
{
    Write-Log "Error: $_"
    exit 1
}
