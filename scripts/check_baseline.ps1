param(
    [string]$HarnessRoot = (Join-Path $PSScriptRoot "..\..\redstone-harness")
)

# v1.0 基线产物 SHA-256 核对：任何重构都不得改变已验收的 4x4 / 8x8 / 16x16 点阵屏产物。
# v1.0 baseline SHA-256 guard for the accepted dot-matrix artifacts.

$ErrorActionPreference = "Stop"
$baseline = [ordered]@{
    "schems\dot_matrix_4x4.schem"    = "D65A37470068BADE4C097054EB6DD78E7154D3E03FE68DC5BF1F6DF8682C2C30"
    "specs\dot_matrix_4x4.json"      = "5FC93AE6B2CCA50E2604984AD2554EAEAFDC55C06FF43459B176D03FB5FBB6D9"
    "schems\dot_matrix_4x4.litematic"= "C62CFFD7F90750940A32B7B0A18D13DC76AEB1A19799A63A3D38B54E2D118149"
    "schems\dot_matrix_8x8.schem"    = "514563E5E02001A50DE6534ECEE8531F95838429E6FE58C2237F5DFEE36F5D96"
    "specs\dot_matrix_8x8.json"      = "2F034931DF2B15EAC9D1239B4FF388261AC4A5770F180760F6304FA8DA3CFA92"
    "schems\dot_matrix_8x8.litematic"= "21B06D5E329C16AB95F1E2F42F080CCA2DEA4B56E350D8EF90424CC3E89888FE"
    "schems\dot_matrix_16x16.schem"  = "CCD804E643EE921CF4F7BDF98719131D7D806CE7ADCF58CD16A2AD056CD5311A"
    "specs\dot_matrix_16x16.json"    = "23690147E1CF45030094E06455DA5F8C9A7BCEC3E580842444A56CAC8119DDFB"
    "schems\dot_matrix_16x16.litematic" = "F80C539D911925FC48C00A28A49D99DADDB4A895DC2991A5795ADE5D92293760"
}

if (-not (Test-Path -LiteralPath $HarnessRoot)) {
    Write-Error "找不到 harness 目录: $HarnessRoot"
    exit 2
}

$failed = 0
foreach ($rel in $baseline.Keys) {
    $path = Join-Path $HarnessRoot $rel
    if (-not (Test-Path -LiteralPath $path)) {
        Write-Output "MISSING  $rel"
        $failed++
        continue
    }
    $actual = (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash
    if ($actual -eq $baseline[$rel]) {
        Write-Output "OK       $rel  $($baseline[$rel].Substring(0,16))"
    } else {
        Write-Output "MISMATCH $rel"
        Write-Output "  expected: $($baseline[$rel])"
        Write-Output "  actual  : $actual"
        $failed++
    }
}

if ($failed -gt 0) {
    Write-Output "基线核对失败: $failed / $($baseline.Count) 个文件不一致"
    exit 1
}
Write-Output "基线核对通过: $($baseline.Count) / $($baseline.Count) 个产物逐字节一致"
