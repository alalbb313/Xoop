# Package the exact executable that passed the Windows architecture check.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][ValidateSet('x86_64', 'x86', 'arm64')][string]$Arch,
    [Parameter(Mandatory)][ValidatePattern('^\d+\.\d+\.\d+$')][string]$Version
)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$base = Join-Path $root "dist\xoop-windows-$Arch"
$exe = "$base.exe"
$setup = "$base-setup.exe"
$portable = "$base-portable.zip"
$sha = (Get-FileHash -LiteralPath $exe -Algorithm SHA256).Hash
if ([Diagnostics.FileVersionInfo]::GetVersionInfo($exe).ProductVersion -ne $Version) {
    throw "Unexpected application version in $exe"
}

# Add exactly one file, with a stable name that survives portable upgrades.
if (Test-Path -LiteralPath $portable) { Remove-Item -LiteralPath $portable }
$zip = [IO.Compression.ZipFile]::Open($portable, [IO.Compression.ZipArchiveMode]::Create)
try {
    [void][IO.Compression.ZipFileExtensions]::CreateEntryFromFile($zip, $exe, 'Xoop.exe')
} finally {
    $zip.Dispose()
}
$zip = [IO.Compression.ZipFile]::OpenRead($portable)
try {
    if ($zip.Entries.Count -ne 1 -or $zip.Entries[0].FullName -cne 'Xoop.exe') {
        throw 'Invalid portable archive contents'
    }
    $stream = $zip.Entries[0].Open()
    try {
        if ((Get-FileHash -InputStream $stream -Algorithm SHA256).Hash -ne $sha) {
            throw 'The portable executable differs from the verified application'
        }
    } finally {
        $stream.Dispose()
    }
} finally {
    $zip.Dispose()
}

# The windows-2025 image includes Inno Setup 6, sometimes outside PATH.
$compiler = @(
    "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe"
    "$env:ProgramFiles\Inno Setup 6\ISCC.exe"
    (Get-Command ISCC.exe -CommandType Application -ErrorAction SilentlyContinue).Source
) | Where-Object { $_ -and (Test-Path -LiteralPath $_ -PathType Leaf) } | Select-Object -First 1
if (-not $compiler) { throw 'Inno Setup 6.3 or newer is required to build the installer.' }

$options = @('/Qp', "/DXoopVersion=$Version", "/DXoopArch=$Arch")
$compilerInfo = [Diagnostics.FileVersionInfo]::GetVersionInfo($compiler)
$inno = [Version]::new($compilerInfo.FileMajorPart, $compilerInfo.FileMinorPart, $compilerInfo.FileBuildPart)
if ($inno -lt [Version]'6.3.0') { throw "Inno Setup $inno is too old. Use 6.3 or newer." }
if ($inno -lt [Version]'6.5.2') {
    # Older Inno releases only accept BMPs. Match their white modern page
    # when flattening the transparent application icon.
    Add-Type -AssemblyName System.Drawing
    $bmpDir = Join-Path $root "target\installer-$Arch"
    [void][IO.Directory]::CreateDirectory($bmpDir)
    foreach ($asset in 'windows\installer\Panel', 'icons\Classic') {
        $image = [Drawing.Image]::FromFile((Join-Path $root "assets\$asset.png"))
        try {
            $bitmap = [Drawing.Bitmap]::new($image.Width, $image.Height, [Drawing.Imaging.PixelFormat]::Format24bppRgb)
            try {
                $canvas = [Drawing.Graphics]::FromImage($bitmap)
                try {
                    $canvas.Clear([Drawing.Color]::White)
                    $canvas.DrawImageUnscaled($image, 0, 0)
                } finally { $canvas.Dispose() }
                $bitmap.Save((Join-Path $bmpDir "$(Split-Path $asset -Leaf).bmp"), [Drawing.Imaging.ImageFormat]::Bmp)
            } finally { $bitmap.Dispose() }
        } finally { $image.Dispose() }
    }
    $options += "/DXoopBmpDir=$bmpDir"
}
# Use the same multi-resolution resource as Xoop.exe, including for native
# builds that do not set a target triple. Inno also uses it for Uninstall.
$target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $root 'target' }
if ($env:BUILD_TARGET) { $target = Join-Path $target $env:BUILD_TARGET }
$build = Join-Path $target 'release\build'
if (Test-Path -LiteralPath $build -PathType Container) {
    $icon = Get-ChildItem -LiteralPath $build -Recurse -Filter xoop.ico -File |
        Sort-Object LastWriteTimeUtc -Descending | Select-Object -First 1
    if ($icon) { $options += "/DXoopIcon=$($icon.FullName)" }
}
& $compiler @options (Join-Path $PSScriptRoot 'xoop-windows.iss')
if ($LASTEXITCODE -ne 0) { throw "ISCC failed with exit code $LASTEXITCODE" }
# Inno Setup writes its strings into fixed-width, space-padded resources.
# Check the displayed version and the numeric product version independently.
$info = [Diagnostics.FileVersionInfo]::GetVersionInfo($setup)
$numeric = ($info.ProductMajorPart, $info.ProductMinorPart, $info.ProductBuildPart, $info.ProductPrivatePart) -join '.'
if ($info.ProductVersion.TrimEnd() -ne $Version -or $numeric -ne "$Version.0") {
    throw "Expected installer version $Version, found '$($info.ProductVersion)' ($numeric) in $setup"
}

# Only disposable GitHub-hosted runners may exercise Start menu and uninstall registration.
# The x64 host cannot install an ARM64-only package.
if ($env:GITHUB_ACTIONS -eq 'true' -and $env:XOOP_RUNNER_ENVIRONMENT -eq 'github-hosted' -and $Arch -ne 'arm64') {
    $testDir = Join-Path $root ".local\installer check $Arch"
    if (Test-Path -LiteralPath $testDir) { throw "Test directory already exists: $testDir" }
    $silent = @('/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART')
    $installed = Join-Path $testDir 'Xoop.exe'
    $probe = Join-Path $testDir '.loop-data\keep.txt'
    foreach ($pass in 1, 2) {
        # Exercise the bundled Chinese overlay when upgrading an English install.
        $language = if ($pass -eq 1) { 'en' } else { 'zhCN' }
        $arguments = $silent + @('/SP-', "/LANG=$language", '/NOCLOSEAPPLICATIONS', "/DIR=`"$testDir`"")
        $process = Start-Process -FilePath $setup -ArgumentList $arguments -PassThru -Wait
        if ($process.ExitCode -ne 0 -or (Get-FileHash -LiteralPath $installed).Hash -ne $sha) {
            throw "Installer verification failed on pass $pass"
        }
        if ($pass -eq 1) {
            [void](New-Item -ItemType Directory -Path (Split-Path -Parent $probe))
            Set-Content -LiteralPath $probe -Value 'preserve'
        }
    }
    $uninstaller = Join-Path $testDir 'unins000.exe'
    $process = Start-Process -FilePath $uninstaller -ArgumentList $silent -PassThru -Wait
    if ($process.ExitCode -ne 0 -or (Test-Path -LiteralPath $installed) -or
        (Get-Content -LiteralPath $probe) -ne 'preserve') {
        throw 'Uninstall failed or removed user data'
    }
    Write-Host "Verified installation, upgrade and removal for $Arch"
}
Write-Host "Verified Windows $Arch installer and portable ZIP for Xoop $Version"
