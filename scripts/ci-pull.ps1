param(
    [string]$Dest = "ci-branch"
)

$ErrorActionPreference = "Stop"

function Test-IsWorktreeOfThisRepo {
    param([string]$Path)

    if (-not (Test-Path -LiteralPath $Path -PathType Container)) { return $false }

    $destFull = ((Resolve-Path -LiteralPath $Path).Path -replace "\\", "/").TrimEnd("/")
    $wtLines = git worktree list --porcelain
    if ($LASTEXITCODE -ne 0) { throw "git worktree list failed" }

    foreach ($line in $wtLines) {
        if ($line -match "^worktree\s+(.+)$") {
            $wt = ($Matches[1].Trim() -replace "\\", "/").TrimEnd("/")
            if ([string]::Equals($wt, $destFull, [System.StringComparison]::OrdinalIgnoreCase)) {
                return $true
            }
        }
    }
    return $false
}

function Get-RunNumber {
    param([string]$Name)

    # Run directories are named <run_number>-<run_id>-<sha>.
    $first = ($Name -split "-")[0]
    $n = [long]0
    if ([long]::TryParse($first, [ref]$n)) { return $n }
    return [long]-1
}

Write-Host "Fetching origin/ci ..."
git fetch origin ci
if ($LASTEXITCODE -ne 0) {
    throw "git fetch origin ci failed - does the ci branch exist on origin yet?"
}

if (Test-IsWorktreeOfThisRepo -Path $Dest) {
    $branch = (git -C $Dest rev-parse --abbrev-ref HEAD).Trim()
    if ($branch -eq "HEAD") {
        # Detached worktree (created by the --detach fallback): move it to origin/ci.
        git -C $Dest fetch origin ci
        if ($LASTEXITCODE -ne 0) { throw "git fetch in '$Dest' failed" }
        git -C $Dest checkout --detach origin/ci
        if ($LASTEXITCODE -ne 0) { throw "git checkout in '$Dest' failed" }
    }
    else {
        git -C $Dest pull --ff-only
        if ($LASTEXITCODE -ne 0) {
            # No upstream configured: fast-forward onto origin/ci explicitly.
            git -C $Dest fetch origin ci
            if ($LASTEXITCODE -ne 0) { throw "git fetch in '$Dest' failed" }
            git -C $Dest merge --ff-only origin/ci
            if ($LASTEXITCODE -ne 0) { throw "Updating '$Dest' to origin/ci failed" }
        }
    }
}
elseif (Test-Path -LiteralPath $Dest) {
    throw "'$Dest' already exists but is not a worktree of this repository."
}
else {
    git worktree add -B ci $Dest origin/ci
    if ($LASTEXITCODE -ne 0) {
        # A local `ci` branch is probably checked out in another worktree.
        git worktree add --detach $Dest origin/ci
        if ($LASTEXITCODE -ne 0) { throw "git worktree add failed" }
    }
}

$runsDir = Join-Path $Dest "runs"
if (-not (Test-Path -LiteralPath $runsDir -PathType Container)) {
    throw "No runs/ directory in '$Dest' - has the publish job run yet?"
}

$latest = Get-ChildItem -LiteralPath $runsDir -Directory |
    Sort-Object -Property @{ Expression = { Get-RunNumber $_.Name }; Descending = $true },
                           @{ Expression = { $_.Name }; Descending = $true } |
    Select-Object -First 1

if (-not $latest) { throw "No run directories found under '$runsDir'." }

$latestPath = (Resolve-Path -LiteralPath $latest.FullName).Path

Write-Host ""
Write-Host "Latest run: $latestPath"
Write-Host "Top-level contents:"
Get-ChildItem -LiteralPath $latestPath | ForEach-Object { Write-Host ("  {0}" -f $_.Name) }

$binaries = @(Get-ChildItem -LiteralPath $latestPath -Recurse -File |
    Where-Object { $_.Name -in @("great.exe", "great-windows-x86_64.zip") })

Write-Host ""
if ($binaries.Count -gt 0) {
    foreach ($b in $binaries) { Write-Host ("Binary: {0}" -f $b.FullName) }
}
else {
    Write-Host "No great.exe / great-windows-x86_64.zip found in the latest run."
}
