# Build a self-contained desktop executable with the native Windows Rust toolchain.
param([switch]$Verify)

$ErrorActionPreference = 'Stop'
$previousFxc = $env:GPUI_FXC_PATH
$previousFlags = $env:RUSTFLAGS
Push-Location (Join-Path $PSScriptRoot '..\..')
try {
    if (-not $env:GPUI_FXC_PATH) {
        $fxc = Get-Command fxc.exe -ErrorAction SilentlyContinue | Select-Object -First 1
        if ($fxc) {
            $env:GPUI_FXC_PATH = $fxc.Source
        } else {
            $sdk = "${env:ProgramFiles(x86)}\Windows Kits\10\bin"
            $env:GPUI_FXC_PATH = Get-ChildItem "$sdk\*\x64\fxc.exe" -ErrorAction SilentlyContinue |
                Sort-Object { [version]$_.Directory.Parent.Name } -Descending |
                Select-Object -First 1 -ExpandProperty FullName
        }
    }
    if (-not $env:GPUI_FXC_PATH -or -not (Test-Path -LiteralPath $env:GPUI_FXC_PATH -PathType Leaf)) {
        throw 'Install a Windows SDK containing fxc.exe or set GPUI_FXC_PATH to the compiler.'
    }
    $metadata = cargo metadata --locked --format-version 1 --no-deps | ConvertFrom-Json
    if ($LASTEXITCODE -ne 0) { throw 'Could not read Cargo metadata.' }
    $version = ($metadata.packages | Where-Object name -eq 'glosser').version
    $target = (rustc -vV | Select-String '^host: (.+)$').Matches.Groups[1].Value
    if ($target -notmatch '^([^-]+)-pc-windows-') { throw 'Use a native Windows Rust toolchain.' }
    $arch = $Matches[1]
    if ($Verify) {
        # GPUI also needs the SDK shader compiler when building its test dependencies.
        cargo test --locked --features gpui-ui
        if ($LASTEXITCODE -ne 0) { throw 'Windows tests failed.' }
        cargo clippy --locked --features gpui-ui --all-targets --no-deps -- -D warnings
        if ($LASTEXITCODE -ne 0) { throw 'Windows Clippy checks failed.' }
    }
    $release = Join-Path $metadata.target_directory 'release'
    $binary = Join-Path $release 'glosser.exe'
    $targetArgs = @()
    if ($target.EndsWith('-msvc')) {
        # Keep the Visual C++ runtime in the executable. Limit this flag to target crates.
        $env:RUSTFLAGS = "$previousFlags -Ctarget-feature=+crt-static"
        $targetArgs = @('--target', $target)
        $binary = Join-Path $metadata.target_directory "$target\release\glosser.exe"
    }
    cargo build --locked --release --features gpui-ui --bin glosser @targetArgs
    if ($LASTEXITCODE -ne 0) { throw 'Windows build failed.' }

    $info = (Get-Item -LiteralPath $binary).VersionInfo
    if ($info.ProductName -ne 'Glosser' -or $info.ProductVersion -ne $version) {
        throw 'Windows resources do not match the Cargo package.'
    }
    New-Item -ItemType Directory -Force -Path $release | Out-Null
    $archive = Join-Path $release "Glosser-$version-windows-$arch.zip"
    Compress-Archive -LiteralPath $binary -DestinationPath $archive -Force
    Write-Output "Created $archive"
} finally {
    $env:GPUI_FXC_PATH = $previousFxc
    $env:RUSTFLAGS = $previousFlags
    Pop-Location
}
