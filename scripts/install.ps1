$ErrorActionPreference = "Stop"

$Repo = "matthewyjiang/rho"
$Website = "https://github.com/$Repo"
$Api = "https://api.github.com/repos/$Repo"
$BinName = "rho.exe"
$Version = if ($env:RHO_VERSION) { $env:RHO_VERSION } else { "latest" }
$IsWindowsHost = if (Get-Variable -Name IsWindows -ErrorAction SilentlyContinue) { $IsWindows } else { $true }
if (-not $IsWindowsHost) {
    throw "install.ps1 only supports Windows. On Linux or macOS, use scripts/install.sh instead."
}
$InstallDir = if ($env:RHO_INSTALL_DIR) { $env:RHO_INSTALL_DIR } else { Join-Path $env:LOCALAPPDATA "Programs\rho\bin" }
$Target = "x86_64-pc-windows-msvc"
$Asset = "rho-$Target.zip"

function Invoke-Download($Uri, $OutFile, $Required) {
    try {
        Invoke-WebRequest -Uri $Uri -OutFile $OutFile
        return $true
    } catch {
        if ($Required) {
            throw "failed to download $Uri. Check that the release exists and includes $Asset. Original error: $($_.Exception.Message)"
        }
        return $false
    }
}

# Asks GitHub for $Uri: the answer's status, headers and body. Throws, saying
# why, when there is no answer or it is cut off.
function Invoke-GitHub($Uri, $Method) {
    $Request = [System.Net.HttpWebRequest]::Create($Uri)
    $Request.Method = $Method
    $Request.UserAgent = "rho-installer"
    # A HEAD asks where a redirect leads.
    $Request.AllowAutoRedirect = $Method -eq "GET"
    # In milliseconds, as rho's own lookup: a network that drops traffic does
    # not take long to fail. The second is for each read of the body.
    $Request.Timeout = 10000
    $Request.ReadWriteTimeout = 10000
    try {
        $Response = $Request.GetResponse()
    } catch {
        # An HTTP error is an answer too, held by the innermost exception.
        $Failure = $_.Exception
        while ($Failure.InnerException -and -not $Failure.Response) { $Failure = $Failure.InnerException }
        $Response = $Failure.Response
        if (-not $Response) {
            throw "Can't reach GitHub ($($Failure.Message)). Check this machine's internet connection, proxy or firewall, then try again"
        }
    }
    try {
        $Reader = New-Object System.IO.StreamReader($Response.GetResponseStream())
        return [PSCustomObject]@{
            Status = [int]$Response.StatusCode
            Location = $Response.Headers["Location"]
            Remaining = $Response.Headers["x-ratelimit-remaining"]
            Reset = $Response.Headers["x-ratelimit-reset"]
            RetryAfter = $Response.Headers["retry-after"]
            Body = $Reader.ReadToEnd()
        }
    } catch {
        throw "GitHub's answer could not be read ($($_.Exception.GetBaseException().Message)). Try again later"
    } finally {
        $Response.Close()
    }
}

# Why GitHub's $Answer is no release, as `rho update` says it.
function Get-LookupFailure($Answer) {
    $Now = [DateTimeOffset]::UtcNow
    $Until = $null
    $Seconds = [long]0
    if ($Answer.Remaining -eq "0" -and [long]::TryParse($Answer.Reset, [ref]$Seconds)) {
        $Until = [DateTimeOffset]::FromUnixTimeSeconds($Seconds)
    } elseif ([long]::TryParse($Answer.RetryAfter, [ref]$Seconds)) {
        $Until = $Now.AddSeconds($Seconds)
    }
    $Limited = $Answer.Remaining -eq "0" -or $Answer.RetryAfter
    if (-not ($Limited -and $Answer.Status -in 403, 429)) {
        return "GitHub answered $($Answer.Status). Try again later"
    }
    # Rounded up to the minute, so trying again then is not too early.
    $When = if ($Until) { "after " + $Until.AddSeconds(59).ToLocalTime().ToString("HH:mm '(UTC'zzz')'", [Globalization.CultureInfo]::InvariantCulture) } else { "in an hour" }
    return "GitHub's hourly limit for this network address is used up. Try again $When"
}

# The tag of the release marked Latest on GitHub's website, if it is a rho
# release with the files to install. The website does not count against the
# API's limit of 60 requests an hour per address.
function Get-LatestTagFromWebsite {
    try {
        $Tag = "$((Invoke-GitHub "$Website/releases/latest" "HEAD").Location)".Split("/")[-1]
        if ($Tag -notlike "rho-coding-agent-v*") { return $null }
        foreach ($File in $Asset, "$Asset.sha256") {
            if ((Invoke-GitHub "$Website/releases/download/$Tag/$File" "HEAD").Status -ge 400) { return $null }
        }
        return $Tag
    } catch {
        # The API is asked next, and says what is wrong if it fails too.
        return $null
    }
}

# The first published rho release in the API's list, newest first, with the
# files to install.
function Get-LatestTagFromApi {
    $Answer = Invoke-GitHub "$Api/releases?per_page=100" "GET"
    if ($Answer.Status -ne 200) { throw (Get-LookupFailure $Answer) }
    try {
        $Releases = $Answer.Body | ConvertFrom-Json
    } catch {
        throw "GitHub's answer could not be read (it is not JSON). Try again later"
    }
    $Release = $Releases | Where-Object {
        $_.tag_name -like "rho-coding-agent-v*" -and -not $_.draft -and -not $_.prerelease -and
        $_.assets.name -contains $Asset -and $_.assets.name -contains "$Asset.sha256"
    } | Select-Object -First 1
    if (-not $Release) {
        throw "GitHub lists no rho-coding-agent release with the files this machine needs, $Asset and $Asset.sha256"
    }
    return $Release.tag_name
}

function Get-ReleaseTag {
    if ($Version -eq "latest") {
        $Tag = Get-LatestTagFromWebsite
        if ($Tag) { return $Tag }
        return Get-LatestTagFromApi
    }
    # A pinned release is not looked up: its download says what is wrong.
    if ($Version -like "rho-coding-agent-*") { return $Version }
    if ($Version -match "^\d+\.\d+\.\d+([+-].*)?$") { return "rho-coding-agent-v$Version" }
    return "rho-coding-agent-$Version"
}

function Get-AssetUrl {
    return "$Website/releases/download/$(Get-ReleaseTag)/$Asset"
}

function Add-ToUserPath($Dir) {
    $UserPath = [Environment]::GetEnvironmentVariable("Path", "User")
    $Parts = @()
    if ($UserPath) {
        $Parts = $UserPath -split ";" | Where-Object { $_ }
    }

    if ($Parts -contains $Dir) {
        return $false
    }

    $NewPath = if ($UserPath) { "$UserPath;$Dir" } else { $Dir }
    [Environment]::SetEnvironmentVariable("Path", $NewPath, "User")
    $env:Path = "$env:Path;$Dir"
    return $true
}

# Puts the program $Source at $Destination once it runs there; a failure leaves
# the rho that was there. Windows refuses to write over a program that runs, as
# the daemon does, but lets it be renamed. So the old one moves aside, as
# `rho update` names it (update_in_place.rs), and rho removes it once nothing
# runs it.
function Move-IntoPlace($Source, $Destination) {
    $Stem = [System.IO.Path]::ChangeExtension($Destination, $null).TrimEnd(".")
    $Staged = "$Stem.new-$PID.exe"
    $Aside = "$Stem.old-$([DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds())000000-$PID.exe"
    try {
        [System.IO.File]::Copy($Source, $Staged, $true)
        $Runs = try { & $Staged --version | Out-Null; $LASTEXITCODE -eq 0 } catch { $false }
        if (-not $Runs) { throw "the downloaded rho could not run on this machine; nothing was changed. For other ways to install Rho, see https://matthewyjiang.github.io/rho/installation" }
        if ([System.IO.File]::Exists($Destination)) { [System.IO.File]::Move($Destination, $Aside) }
        [System.IO.File]::Move($Staged, $Destination)
    } finally {
        # Also when Ctrl+C ends this between the two moves.
        if ([System.IO.File]::Exists($Aside) -and -not [System.IO.File]::Exists($Destination)) {
            [System.IO.File]::Move($Aside, $Destination)
        }
        Remove-Item -Force -LiteralPath $Staged, $Aside -ErrorAction SilentlyContinue
    }
}

# Applies RHO_CREDENTIAL_STORE when set. Otherwise prints the "unset" note only
# on a fresh install (no rho.exe at the install path before this run) with no
# saved backend choice. Updates stay quiet: telling whether an older install
# holds OS-store logins would mean reading the keyring, and the first /login
# still asks while no choice is saved.
function Set-CredentialStorePreference($RhoPath, $FreshInstall) {
    if (-not $env:RHO_CREDENTIAL_STORE) {
        if ($FreshInstall -and "$(& $RhoPath credential-store status)".Trim() -eq "unset") {
            Write-Host "note: credential store left unset (OS default until first login)."
            Write-Host "      choose a backend at first /login, or run:"
            Write-Host "      '$RhoPath credential-store set os|file'"
        }
        return
    }

    if ($env:RHO_CREDENTIAL_STORE -eq "file") {
        & $RhoPath credential-store probe file
        if ($LASTEXITCODE -ne 0) {
            throw "local file credential storage is unavailable"
        }
    }
    & $RhoPath credential-store set $env:RHO_CREDENTIAL_STORE
    if ($LASTEXITCODE -ne 0) {
        throw "failed to set credential store to $env:RHO_CREDENTIAL_STORE"
    }
}

if (-not [Environment]::Is64BitOperatingSystem) {
    throw "rho prebuilt binaries currently require 64-bit Windows"
}

$Url = Get-AssetUrl
$TempDir = Join-Path ([System.IO.Path]::GetTempPath()) "rho-install-$([System.Guid]::NewGuid())"
$Archive = Join-Path $TempDir $Asset
$Checksum = "$Archive.sha256"

New-Item -ItemType Directory -Force -Path $TempDir | Out-Null
try {
    Write-Host "downloading $Url..."
    Invoke-Download $Url $Archive $true | Out-Null

    if (-not (Invoke-Download "$Url.sha256" $Checksum $false)) {
        throw "failed to download required checksum: $Url.sha256"
    }
    $Expected = ((Get-Content $Checksum -Raw) -split "\s+")[0].Trim().ToLowerInvariant()
    $Actual = (Get-FileHash -Algorithm SHA256 $Archive).Hash.ToLowerInvariant()
    if ([string]::IsNullOrWhiteSpace($Expected) -or $Actual -ne $Expected) {
        throw "checksum verification failed for $Url"
    }

    Expand-Archive -Path $Archive -DestinationPath $TempDir -Force
    New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
    $Source = Join-Path $TempDir $BinName
    $Destination = Join-Path (Convert-Path -LiteralPath $InstallDir) $BinName
    $FreshInstall = -not (Test-Path -LiteralPath $Destination)

    Move-IntoPlace $Source $Destination

    $PathChanged = Add-ToUserPath $InstallDir
    Write-Host "rho installed to $Destination"
    Set-CredentialStorePreference $Destination $FreshInstall
    if ($PathChanged) {
        Write-Host "added $InstallDir to your user PATH. restart your terminal if rho is not found."
    }
} finally {
    Remove-Item -Recurse -Force $TempDir -ErrorAction SilentlyContinue
}
