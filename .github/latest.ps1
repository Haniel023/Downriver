# Writes out/latest.json, where installed copies of Downriver learn about this version.
# Fails if they would refuse the update.
param([Parameter(Mandatory)] [string] $Tag, [Parameter(Mandatory)] [string] $SignatureFile)
$ErrorActionPreference = "Stop"

$config = Get-Content src-tauri/tauri.conf.json -Raw | ConvertFrom-Json
$version = $config.version
if ($Tag -ne "v$version") { throw "The tag is $Tag, but the version is $version." }

# Signatures and public keys both name their key in bytes 2 to 9 of the second line.
function Get-KeyId([string] $Encoded) {
    $text = [Text.Encoding]::UTF8.GetString([Convert]::FromBase64String($Encoded))
    [BitConverter]::ToString([Convert]::FromBase64String($text.Split("`n")[1].Trim()), 2, 8)
}
$signature = (Get-Content $SignatureFile -Raw).Trim()
if ((Get-KeyId $signature) -ne (Get-KeyId $config.plugins.updater.pubkey)) {
    throw "The signing key doesn't match the public key in tauri.conf.json."
}

[ordered]@{
    version   = $version
    pub_date  = [DateTime]::UtcNow.ToString("yyyy-MM-ddTHH:mm:ssZ")
    platforms = @{
        "windows-x86_64" = @{
            signature = $signature
            url       = "https://github.com/Haniel023/Downriver/releases/download/$Tag/Downriver-Setup.exe"
        }
    }
} | ConvertTo-Json -Depth 5 | Out-File out/latest.json -Encoding ascii
