# Installs nestlet and its host on Windows x86-64 for this user, without administrator permission:
#   powershell -c "irm https://github.com/tinfra-dev/nestlet/releases/latest/download/install.ps1 | iex"
# NESTLET_VERSION=X.Y.Z picks a release instead of the latest one. Each version has its directory in
# %LOCALAPPDATA%\nestlet\versions, and %LOCALAPPDATA%\nestlet\bin leads to the programs of the current one.
# It runs in Windows PowerShell 5.1, inside the user's session: it throws and never exits.
& {
    $ErrorActionPreference = 'Stop'
    $ProgressPreference = 'SilentlyContinue' # Its progress bar makes a download many times slower.
    $repo = 'https://github.com/tinfra-dev/nestlet/releases'

    if ($env:OS -ne 'Windows_NT') { throw 'install.ps1 is for Windows; on Linux and macOS use install.sh' }
    # The system's own architecture: this process may be an emulated one.
    $arch = Get-ItemPropertyValue 'HKLM:\SYSTEM\CurrentControlSet\Control\Session Manager\Environment' PROCESSOR_ARCHITECTURE
    if ($arch -ne 'AMD64') { throw "Nestlet needs Windows on x86-64, and this is Windows on $arch" }

    $version = $env:NESTLET_VERSION -replace '^v', ''
    if (-not $version) {
        $request = [Net.WebRequest]::Create("$repo/latest")
        $request.AllowAutoRedirect = $false
        $response = $request.GetResponse()
        $version = $response.Headers['Location'] -replace '^.*/v', ''
        $response.Close()
    }
    if ($version -notmatch '^\d+\.\d+\.\d+(-dev\.\d+)?$') { throw "'$version' is not a Nestlet version" }
    $base = if ($env:NESTLET_DOWNLOAD_BASE) { $env:NESTLET_DOWNLOAD_BASE } else { "$repo/download/v$version" }

    $local = Join-Path $env:LOCALAPPDATA 'nestlet'
    $versions = Join-Path $local 'versions'
    $bin = Join-Path $local 'bin'
    $target = Join-Path $versions $version
    $archive = "nestlet-$version-x86_64-windows.zip"
    $new = Join-Path $versions ('.new-' + [Guid]::NewGuid().ToString('N').Substring(0, 8))
    New-Item -ItemType Directory -Force $new | Out-Null
    try {
        Write-Host "nestlet ${version}: downloading $archive"
        try {
            Invoke-WebRequest -UseBasicParsing "$base/$archive.sha256" -OutFile "$new\sha256"
            Invoke-WebRequest -UseBasicParsing "$base/$archive" -OutFile "$new\$archive"
        } catch [Net.WebException] {
            if ($_.Exception.Response -and [int]$_.Exception.Response.StatusCode -eq 404) {
                throw "release $version has no Windows build"
            }
            throw
        }
        $expected = ((Get-Content -Raw "$new\sha256").Trim() -split '\s+')[0]
        $actual = (Get-FileHash -Algorithm SHA256 "$new\$archive").Hash
        if ($actual -ne $expected) {
            throw "$archive does not match its SHA-256 (expected $expected, got $actual): nothing was installed"
        }
        Expand-Archive "$new\$archive" "$new\files"
        $said = & "$new\files\bin\nestlet.exe" --version
        if ($LASTEXITCODE -ne 0) { throw 'the downloaded nestlet.exe does not run on this computer: nothing was installed' }

        # Windows does not replace a program that runs, so the host ends first; it says what that does to machines.
        $previous = $null
        if (Test-Path "$bin\nestlet.exe") {
            $previous = Split-Path -Leaf (Split-Path ((Get-Item $bin).Target | Select-Object -First 1))
            & "$bin\nestlet.exe" daemon stop
            if ($LASTEXITCODE -ne 0) { throw 'the host that is running did not stop: nothing was installed' }
        }
        # Windows renames no directory while something in it is open, as an antivirus does with files that
        # were just written, so a rename is tried for a few seconds.
        function Move-Patiently($from, $to) {
            for ($try = 1; ; $try++) {
                try { [IO.Directory]::Move($from, $to); return $true } catch {
                    if ($try -ge 10) { return $false }
                    Start-Sleep -Milliseconds 500
                }
            }
        }
        $old = "$new.old"
        if ((Test-Path $target) -and -not (Move-Patiently $target $old)) {
            throw "$target is in use: close the terminals and programs that use it and try again"
        }
        if (-not (Move-Patiently "$new\files" $target)) {
            if (Test-Path $old) { [IO.Directory]::Move($old, $target) }
            throw "cannot rename the new files to ${target}, something has them open (an antivirus?): nothing was installed, try again"
        }
        # A junction, which needs no permission; deleting it leaves the directory it leads to.
        if (Test-Path $bin) { [IO.Directory]::Delete($bin) }
        New-Item -ItemType Junction $bin -Target "$target\bin" | Out-Null

        # The one before stays: the entry that starts the host at sign-in names it until `nestlet daemon install`.
        # By name: listed, a directory has its long path even if $versions has a short one (C:\Users\RUNNER~1).
        Get-ChildItem $versions -Force -Directory |
            Where-Object { $_.Name -notin $version, $previous, (Split-Path -Leaf $new) } |
            Remove-Item -Recurse -Force -ErrorAction SilentlyContinue
    } finally {
        Remove-Item -Recurse -Force $new -ErrorAction SilentlyContinue
    }

    # Read and written as it is stored, with the variables that other entries use.
    $key = [Microsoft.Win32.Registry]::CurrentUser.CreateSubKey('Environment')
    $path = [string]$key.GetValue('Path', '', 'DoNotExpandEnvironmentNames')
    if (($path -split ';') -notcontains $bin) {
        $key.SetValue('Path', (@($path.TrimEnd(';'), $bin) -ne '' -join ';'), 'ExpandString')
        # Setting any variable this way tells the desktop to read them again, so a new terminal has the path.
        [Environment]::SetEnvironmentVariable('NESTLET_INSTALLER', $null, 'User')
    }
    $key.Close()
    if (($env:Path -split ';') -notcontains $bin) { $env:Path = "$env:Path;$bin" }

    Write-Host "$said installed in $target"
    Write-Host 'run: nestlet daemon install'
}
