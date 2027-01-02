# Tests how install.ps1 finds a release, against a server on this machine, and
# how it puts the program in place. Runs
# in Windows PowerShell (update_tests.rs) and PowerShell 7 (install_tests.sh).
$ErrorActionPreference = "Stop"

$Ast = [System.Management.Automation.Language.Parser]::ParseFile("$PSScriptRoot/install.ps1", [ref]$null, [ref]$null)
$Ast.FindAll({ $args[0] -is [System.Management.Automation.Language.FunctionDefinitionAst] }, $false) |
    ForEach-Object { . ([ScriptBlock]::Create($_.Extent.Text)) }

$Asset = "rho-x86_64-pc-windows-msvc.zip"
$Server = New-Object System.Net.Sockets.TcpListener([System.Net.IPAddress]::Loopback, 0)
$Server.Start()
$Address = "http://127.0.0.1:$($Server.LocalEndpoint.Port)"
$Answers = [hashtable]::Synchronized(@{})

# Answers each request with $Answers[<path>], else 404, until the listener stops.
$Serving = [PowerShell]::Create().AddScript({
    param($Server, $Answers)
    while ($true) {
        $Client = $Server.AcceptTcpClient()
        $Stream = $Client.GetStream()
        $Reader = New-Object System.IO.StreamReader($Stream)
        $Path = $Reader.ReadLine().Split(" ")[1]
        while ($Reader.ReadLine()) {}
        $Answer = $Answers[$Path]
        if (-not $Answer) { $Answer = "404 Not Found`r`nContent-Length: 0`r`n`r`n" }
        $Bytes = [Text.Encoding]::ASCII.GetBytes("HTTP/1.1 " + $Answer.Replace("`r`n`r`n", "`r`nConnection: close`r`n`r`n"))
        $Stream.Write($Bytes, 0, $Bytes.Length)
        $Client.Close()
    }
}).AddArgument($Server).AddArgument($Answers)
$Serving.BeginInvoke() | Out-Null

function New-Release($Tag, $Files, $Draft) {
    return @{ tag_name = $Tag; draft = $Draft; prerelease = $false; assets = @($Files | ForEach-Object { @{ name = $_ } }) }
}
$Both = $Asset, "$Asset.sha256"
$Body = ConvertTo-Json -Depth 5 -Compress @(
    (New-Release "rho-protocol-v9.0.0" @() $false),
    (New-Release "rho-coding-agent-v1.6.0" $Both $true),
    (New-Release "rho-coding-agent-v1.5.0" @($Asset) $false),
    (New-Release "rho-coding-agent-v1.4.1" $Both $false)
)
$List = "200 OK`r`nContent-Length: $($Body.Length)`r`n`r`n$Body"
$Reset = [DateTimeOffset]::UtcNow.AddMinutes(25)
$Limited = "403 Forbidden`r`nX-RateLimit-Remaining: 0`r`nX-RateLimit-Reset: $($Reset.ToUnixTimeSeconds())`r`nContent-Length: 0`r`n`r`n"
$After = $Reset.AddSeconds(59).ToLocalTime().ToString("HH:mm '(UTC'zzz')'", [Globalization.CultureInfo]::InvariantCulture)
$Refused = "403 Forbidden`r`nContent-Length: 0`r`n`r`n"

$Cases = @(
    @{ Name = "Latest is complete"; Latest = "rho-coding-agent-v1.5.0"; Files = $true; Api = $Limited; Expected = "rho-coding-agent-v1.5.0" },
    @{ Name = "Latest is a library"; Latest = "rho-protocol-v9.0.0"; Api = $List; Expected = "rho-coding-agent-v1.4.1" },
    @{ Name = "Latest has no files"; Latest = "rho-coding-agent-v1.5.0"; Api = $List; Expected = "rho-coding-agent-v1.4.1" },
    @{ Name = "the limit is used up"; Latest = "rho-protocol-v9.0.0"; Api = $Limited; Expected = "GitHub's hourly limit for this network address is used up. Try again after $After" },
    @{ Name = "a proxy refuses"; Api = $Refused; Expected = "GitHub answered 403. Try again later" },
    @{ Name = "the answer is cut off"; Api = $List.Substring(0, $List.Length - 40); Expected = "GitHub's answer could not be read (*). Try again later" },
    @{ Name = "the answer is no JSON"; Api = "200 OK`r`nContent-Length: 6`r`n`r`n<html>"; Expected = "GitHub's answer could not be read (*). Try again later" },
    @{ Name = "a pinned version"; Version = "v1.5.0"; Expected = "rho-coding-agent-v1.5.0" }
)
$Failed = 0
function Assert-Lookup($Name, $Expected) {
    try { $Found = Get-ReleaseTag } catch { $Found = $_.Exception.Message }
    if ($Found -notlike $Expected) {
        Write-Host "error: ${Name}: expected '$Expected', got '$Found'"
        $script:Failed++
    }
}
$Website = $Address
$Api = "$Address/api"
foreach ($Case in $Cases) {
    $Answers.Clear()
    $Version = if ($Case.Version) { $Case.Version } else { "latest" }
    if ($Case.Latest) { $Answers["/releases/latest"] = "302 Found`r`nLocation: $Address/releases/tag/$($Case.Latest)`r`nContent-Length: 0`r`n`r`n" }
    if ($Case.Files) {
        foreach ($File in $Both) { $Answers["/releases/download/$($Case.Latest)/$File"] = "200 OK`r`nContent-Length: 0`r`n`r`n" }
    }
    if ($Case.Api) { $Answers["/api/releases?per_page=100"] = $Case.Api }
    Assert-Lookup $Case.Name $Case.Expected
}
$Server.Stop()
$Version = "latest"
Assert-Lookup "GitHub can't be reached" "Can't reach GitHub (*). Check this machine's internet connection, proxy or firewall, then try again"

# Covers: a rho that doesn't run never takes the place of one that does, and one
# that runs takes it even while the old one is running, as the daemon is, and in
# a folder whose name PowerShell would read as a pattern.
$Dir = Join-Path ([System.IO.Path]::GetTempPath()) "rho-[install]-test-$([System.Guid]::NewGuid())"
New-Item -ItemType Directory -Path $Dir | Out-Null
$Installed = Join-Path $Dir "rho.exe"
$Broken = Join-Path $Dir "broken"
Set-Content -LiteralPath $Broken "not a program"
if ($env:OS -eq "Windows_NT") {
    $Old, $New, $Wait = "$env:SystemRoot\System32\PING.EXE", "$env:SystemRoot\System32\curl.exe", "-n 60 127.0.0.1"
} else {
    $Old, $New, $Wait = (Get-Command sh).Source, (Get-Command curl).Source, '-c "while :; do sleep 1; done"'
}
[System.IO.File]::Copy($Old, $Installed)
$Running = [System.Diagnostics.Process]::Start($Installed, $Wait)
foreach ($Case in @(@{ Name = "a broken rho"; Source = $Broken; Expected = $Old }, @{ Name = "a new rho"; Source = $New; Expected = $New })) {
    try { Move-IntoPlace $Case.Source $Installed } catch { Write-Host "$($Case.Name): $($_.Exception.Message)" }
    if ((Get-FileHash -LiteralPath $Installed).Hash -ne (Get-FileHash $Case.Expected).Hash -or (Get-ChildItem -LiteralPath $Dir -Filter "rho.new-*")) {
        Write-Host "error: $($Case.Name) over a running one left $(Get-ChildItem -LiteralPath $Dir)"
        $Failed++
    }
}
$Running | Stop-Process
$Running.WaitForExit()
Remove-Item -Recurse -Force -LiteralPath $Dir
if ($Failed) { exit 1 }
Write-Host "install.ps1 tests passed"
exit 0
