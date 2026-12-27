[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
function CheckOut($name, $project) {
    git -C $name rev-parse --quiet --verify HEAD >$null 2>$null
    if ($LASTEXITCODE -eq 0) {
        # As text, or PowerShell makes an error of each line.
        $why = git -C $name -c checkout.workers=8 -c checkout.thresholdForParallelism=100 reset --quiet --hard 2>&1 | ForEach-Object { "$_" }
        if ($LASTEXITCODE -eq 0) { return }
    } else {
        $why = 'It has no commit yet, a HEAD that Git cannot read, or is a SHA-256 repository.'
    }
    # Rather than a part of it, which would look like all.
    Remove-Item -Recurse -Force -LiteralPath $name
    $why = "$why"
    $why = $why.Substring(0, [Math]::Min(500, $why.Length))
    [Console]::Error.WriteLine("$project is not here, as it could not be checked out. $why")
}
<checkouts>
$global:LASTEXITCODE = $null
