# Warns before building in an elevated (administrator) shell: everything cargo writes
# to target/ would then be owned by Administrators. Set ALLOW_ROOT=1 to skip.

$principal = [Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()
if (-not $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator))
{
    exit 0
}
if ($env:ALLOW_ROOT)
{
    exit 0
}

Write-Warning @'
You are building as administrator.
Files in target/ will be owned by Administrators and later builds as your normal
user may fail. Run 'make install' from a normal shell instead, it only asks for
administrator rights (UAC) when copying the executable.
'@

if ([Console]::IsInputRedirected -or -not [Environment]::UserInteractive)
{
    Write-Host 'Not running interactively, continuing.'
    exit 0
}

$answer = Read-Host 'Continue anyway? [y/N]'
if ($answer -match '^(y|yes)$')
{
    exit 0
}
Write-Host 'Aborted.'
exit 1
