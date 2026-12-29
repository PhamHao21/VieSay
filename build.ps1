# Tạo bộ cài VieSay_Setup.exe. Chạy: powershell -ExecutionPolicy Bypass -File build.ps1
$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot
$OnnxVersion = '1.32.0'

function Invoke-Step([string]$Name, [scriptblock]$Work) {
    Write-Host "== $Name" -ForegroundColor Cyan
    $global:LASTEXITCODE = 0
    . $Work
    if ($LASTEXITCODE -ne 0) { throw "$Name bị lỗi (mã $LASTEXITCODE)" }
}

# cargo ghi tiến độ ra stderr; PowerShell 5.1 coi đó là lỗi nếu để 'Stop'
function Invoke-Cargo {
    $ErrorActionPreference = 'Continue'
    & cargo @args
}

# Đọc danh sách thư viện bằng UTF-8, không phụ thuộc bảng mã của cửa sổ lệnh
[Console]::OutputEncoding = [Text.Encoding]::UTF8
$Meta = Invoke-Cargo metadata --format-version 1 --locked --filter-platform x86_64-pc-windows-msvc | Out-String | ConvertFrom-Json

Invoke-Step 'Chuẩn bị thành phần đi kèm (thư mục runtime)' {
    New-Item -ItemType Directory -Force runtime | Out-Null
    if (-not (Test-Path runtime\sea_g2p.bin)) {
        $g2p = $Meta.packages | Where-Object name -eq 'sea-g2p-rs'
        Copy-Item (Join-Path (Split-Path $g2p.manifest_path) 'python\sea_g2p\sea_g2p.bin') runtime
    }
    if (-not (Test-Path runtime\ffmpeg.exe)) {
        $ff = Get-Command ffmpeg -ErrorAction SilentlyContinue
        if (-not $ff) { throw 'Chưa có ffmpeg. Cài bằng: winget install Gyan.FFmpeg, rồi mở lại cửa sổ lệnh.' }
        Copy-Item $ff.Source runtime\ffmpeg.exe
    }
    if (-not (Test-Path runtime\onnxruntime.dll)) {
        $name = "onnxruntime-win-x64-$OnnxVersion"
        $zip = Join-Path $env:TEMP "$name.zip"
        [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
        Invoke-WebRequest -UseBasicParsing "https://github.com/microsoft/onnxruntime/releases/download/v$OnnxVersion/$name.zip" -OutFile $zip
        Expand-Archive $zip $env:TEMP -Force
        Copy-Item "$env:TEMP\$name\lib\onnxruntime.dll" runtime
    }
    # Thư viện Visual C++ đặt cạnh chương trình: máy người dùng không cần cài thêm gì
    $vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
    $vs = & $vswhere -latest -products * -property installationPath
    $crt = Get-ChildItem "$vs\VC\Redist\MSVC\*\x64\Microsoft.VC143.CRT" -Directory | Sort-Object FullName | Select-Object -Last 1
    foreach ($dll in 'msvcp140.dll', 'msvcp140_1.dll', 'vcruntime140.dll', 'vcruntime140_1.dll') {
        Copy-Item "$($crt.FullName)\$dll" runtime
    }
}

Invoke-Step 'Chạy test' { Invoke-Cargo test --release --locked }
Invoke-Step 'Biên dịch' { Invoke-Cargo build --release --locked }

Invoke-Step 'Gom vào dist\VieSay' {
    if (Test-Path dist) { Remove-Item dist -Recurse -Force }
    New-Item -ItemType Directory dist\VieSay | Out-Null
    Copy-Item target\release\VieSay.exe, runtime\*, LICENSE_VieNeu.txt, NOTICE_VieNeu.txt, THIRD_PARTY.md dist\VieSay
    Copy-Item ui dist\VieSay\ui -Recurse
    # Giấy phép của mọi thư viện Rust được biên dịch vào chương trình
    $used = @{}
    $Meta.resolve.nodes | ForEach-Object { $used[$_.id] = $true }
    $text = foreach ($p in ($Meta.packages | Where-Object { $used[$_.id] -and $_.name -ne 'viesay' } | Sort-Object name)) {
        '=' * 78
        "$($p.name) $($p.version)  |  $($p.license)  |  $($p.repository)"
        ''
        Get-ChildItem (Split-Path $p.manifest_path) -File | Where-Object Name -match '^(licen[cs]e|copying|notice|unlicense)' |
            ForEach-Object { [IO.File]::ReadAllText($_.FullName) }
    }
    [IO.File]::WriteAllLines("$PWD\dist\VieSay\THIRD_PARTY_RUST.txt", [string[]]$text)
}

Invoke-Step 'Tự kiểm tra bản đóng gói' {
    $env:VIESAY_DATA = Join-Path $env:TEMP 'viesay_selftest'
    try {
        $p = Start-Process dist\VieSay\VieSay.exe --selftest -Wait -PassThru
        [IO.File]::ReadAllText("$env:VIESAY_DATA\selftest.txt")
        $global:LASTEXITCODE = $p.ExitCode
    } finally { Remove-Item Env:VIESAY_DATA }
}

Invoke-Step 'Tạo bộ cài' {
    $iscc = "${env:ProgramFiles(x86)}", $env:ProgramFiles, "$env:LOCALAPPDATA\Programs" |
        ForEach-Object { "$_\Inno Setup 6\ISCC.exe" } | Where-Object { Test-Path $_ } | Select-Object -First 1
    if (-not $iscc) { throw 'Chưa có Inno Setup. Cài bằng: winget install JRSoftware.InnoSetup' }
    $version = ($Meta.packages | Where-Object name -eq 'viesay').version
    & $iscc /Qp "/DAppVersion=$version" installer.iss
}
Get-Item Output\VieSay_Setup.exe | ForEach-Object {
    Write-Host "XONG: $($_.FullName) ($([math]::Round($_.Length / 1MB)) MB)" -ForegroundColor Green
}
