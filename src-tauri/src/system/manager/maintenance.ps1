$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
$request = ConvertFrom-Json -InputObject $env:OPENREVO_MANAGER_INPUT

function Get-UpdateSession {
    $session = New-Object -ComObject Microsoft.Update.Session
    $session.ClientApplicationID = 'OpenRevo Windows Manager'
    return $session
}
function Get-UpdateKey($update) {
    return ('{0}:{1}' -f $update.Identity.UpdateID, $update.Identity.RevisionNumber).ToLowerInvariant()
}
function Get-UpdateBlock($update) {
    if ([int]$update.Type -ne 1) { return 'driver' }
    if ($update.BrowseOnly -eq $true) { return 'optional' }
    if (!$update.EulaAccepted) { return 'license' }
    if (!$update.InstallationBehavior -or $update.InstallationBehavior.CanRequestUserInput) { return 'interaction' }
    if ([int]$update.InstallationBehavior.Impact -eq 2) { return 'exclusive' }
    return ''
}
function Get-UpdateSearch($session, [bool]$online) {
    $searcher = $session.CreateUpdateSearcher()
    $searcher.Online = $online
    $answer = $searcher.Search("IsInstalled=0 and IsHidden=0")
    if ([int]$answer.ResultCode -notin @(2, 3)) { throw ('Windows Update search returned {0}' -f [int]$answer.ResultCode) }
    return $answer
}
function Date-Ms($value) {
    if ($null -eq $value -or ([datetime]$value).Year -lt 2000) { return $null }
    return ([DateTimeOffset]([datetime]$value)).ToUnixTimeMilliseconds()
}
function Get-MsiItem([string]$scope, [string]$key) {
    $root = switch ($scope) {
        'user' { 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall' }
        'machine' { 'HKLM:\Software\Microsoft\Windows\CurrentVersion\Uninstall' }
        'machine32' { 'HKLM:\Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall' }
        default { throw 'Unknown MSI registry scope' }
    }
    try { return Get-ItemProperty -LiteralPath (Join-Path $root $key) }
    catch [System.Management.Automation.ItemNotFoundException] { return $null }
}
function Test-RemovableAppx($p) {
    return ($null -ne $p -and !$p.IsFramework -and !$p.IsResourcePackage -and !$p.NonRemovable -and !$p.IsDevelopmentMode)
}

switch ($env:OPENREVO_MANAGER_OPERATION) {
    'protection' {
        $status = Get-MpComputerStatus
        if (!$status) { throw 'Microsoft Defender has not returned status' }
        $warning = $null
        $visibleThreats = $null
        try {
            $visibleThreats = @(Get-MpThreat | Where-Object { $_.IsActive } | Select-Object -First 40 | ForEach-Object {
                @{ name = [string]$_.ThreatName; id = [string]$_.ThreatID; executed = [bool]$_.DidThreatExecute }
            })
        } catch { $warning = $_.Exception.Message }
        $result = @{
            enabled = $status.AntivirusEnabled; realtime = $status.RealTimeProtectionEnabled
            mode = [string]$status.AMRunningMode; version = [string]$status.AntivirusSignatureVersion
            signature_ms = Date-Ms $status.AntivirusSignatureLastUpdated
            quick_start_ms = Date-Ms $status.QuickScanStartTime; quick_end_ms = Date-Ms $status.QuickScanEndTime
            full_start_ms = Date-Ms $status.FullScanStartTime; full_end_ms = Date-Ms $status.FullScanEndTime
            threats = $visibleThreats; warning = $warning
        }
    }
    'protection_probe' {
        $probe = @{
            available = $false; antivirus_enabled = $null; realtime_enabled = $null
            tamper_protected = $null; windefend_running = $null; running_mode = $null; error = $null
        }
        try {
            $service = Get-Service -Name WinDefend -ErrorAction SilentlyContinue
            if ($null -ne $service) { $probe.windefend_running = [bool]($service.Status -eq 'Running') }
        } catch { }
        try {
            $status = Get-MpComputerStatus -ErrorAction Stop
            if ($status) {
                $probe.available = $true
                $probe.antivirus_enabled = [bool]$status.AntivirusEnabled
                $probe.realtime_enabled = [bool]$status.RealTimeProtectionEnabled
                $probe.running_mode = [string]$status.AMRunningMode
                if ($status.PSObject.Properties.Name -contains 'IsTamperProtected') { $probe.tamper_protected = [bool]$status.IsTamperProtected }
            } else { $probe.error = 'Microsoft Defender has not returned status' }
        } catch { $probe.error = $_.Exception.Message }
        $result = $probe
    }
    'scan' {
        $type = if ($request.full -eq $true) { 'FullScan' } else { 'QuickScan' }
        $requested = [DateTimeOffset]::Now.ToUnixTimeMilliseconds()
        Start-MpScan -ScanType $type -ErrorAction Stop | Out-Null
        $result = @{ accepted = $true; scan_type = $type; requested_ms = $requested }
    }
    'signatures' {
        $old = Get-MpComputerStatus
        Update-MpSignature -ErrorAction Stop | Out-Null
        $new = Get-MpComputerStatus
        if (!$new) { throw 'Microsoft Defender signature version could not be read back' }
        $result = @{ before = [string]$old.AntivirusSignatureVersion; after = [string]$new.AntivirusSignatureVersion;
            signature_ms = Date-Ms $new.AntivirusSignatureLastUpdated }
    }
    'updates' {
        $session = Get-UpdateSession
        $search = Get-UpdateSearch $session $true
        $rows = [Collections.Generic.List[object]]::new()
        for ($i = 0; $i -lt [Math]::Min([int]$search.Updates.Count, 160); $i++) {
            $item = $search.Updates.Item($i)
            $block = Get-UpdateBlock $item
            $rows.Add(@{
                key = Get-UpdateKey $item; title = [string]$item.Title; kb = @($item.KBArticleIDs | ForEach-Object { [string]$_ })
                max_bytes = [long]$item.MaxDownloadSize; downloaded = [bool]$item.IsDownloaded
                installable = ($block -eq ''); block = $block
            })
        }
        $result = @{
            rows = $rows.ToArray(); total = [int]$search.Updates.Count; code = [int]$search.ResultCode
            warning_count = [int]$search.Warnings.Count
        }
    }
    'install' {
        $keys = @($request.keys)
        if ($keys.Count -lt 1 -or $keys.Count -gt 8) { throw 'Select one to eight updates' }
        $wanted = @{}
        foreach ($key in $keys) {
            if ($key -notmatch '^[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}:[0-9]{1,10}$' -or $wanted.ContainsKey([string]$key)) {
                throw 'Invalid or duplicate update identity'
            }
            $wanted[[string]$key] = $null
        }
        $session = Get-UpdateSession
        $search = Get-UpdateSearch $session $false
        for ($i = 0; $i -lt $search.Updates.Count; $i++) {
            $item = $search.Updates.Item($i)
            $key = Get-UpdateKey $item
            if ($wanted.ContainsKey($key)) { $wanted[$key] = $item }
        }
        $download = New-Object -ComObject Microsoft.Update.UpdateColl
        foreach ($key in $keys) {
            $item = $wanted[$key]
            if (!$item -or (Get-UpdateBlock $item)) { throw ('Update changed or needs the Windows Update UI: ' + $key) }
            if (!$item.IsDownloaded) { [void]$download.Add($item) }
        }
        $downloadCode = $null
        if ($download.Count -gt 0) {
            $downloader = $session.CreateUpdateDownloader()
            $downloader.Updates = $download
            $response = $downloader.Download()
            $downloadCode = [int]$response.ResultCode
        }
        $install = New-Object -ComObject Microsoft.Update.UpdateColl
        $rows = [Collections.Generic.List[object]]::new()
        foreach ($key in $keys) {
            $item = $wanted[$key]
            if ($item.IsDownloaded) { [void]$install.Add($item) }
            else { $rows.Add(@{ key = $key; title = [string]$item.Title; state = 'not_downloaded'; code = $downloadCode }) }
        }
        $reboot = $false
        if ($install.Count -gt 0) {
            $installer = $session.CreateUpdateInstaller()
            if ($installer.IsBusy -or $installer.RebootRequiredBeforeInstallation) { throw 'Windows Update is busy or already requires a restart' }
            $installer.ForceQuiet = $true
            $installer.AllowSourcePrompts = $false
            $installer.Updates = $install
            $answer = $installer.Install()
            $reboot = [bool]$answer.RebootRequired
            for ($i = 0; $i -lt $install.Count; $i++) {
                $item = $install.Item($i)
                $detail = $answer.GetUpdateResult($i)
                $code = [int]$detail.ResultCode
                $state = switch ($code) { 2 { 'installed' }; 3 { 'partial' }; default { 'failed' } }
                $rows.Add(@{ key = Get-UpdateKey $item; title = [string]$item.Title; state = $state;
                    code = $code; hresult = ('0x{0:X8}' -f [int]$detail.HResult) })
            }
        }
        $result = @{ rows = $rows.ToArray(); reboot_required = $reboot }
    }
    'uninstall' {
        $key = [string]$request.key
        if ($key -cmatch '^msix:([A-Za-z0-9._-]{12,340})$') {
            $full = $Matches[1]
            $p = Get-AppxPackage | Where-Object { $_.PackageFullName -ceq $full } | Select-Object -First 1
            if (!(Test-RemovableAppx $p) -or $p.Name -cne [string]$request.name) { throw 'The selected removable MSIX app changed or is no longer available' }
            Remove-AppxPackage -Package $full -ErrorAction Stop | Out-Null
            $remaining = @(Get-AppxPackage | Where-Object { $_.PackageFullName -ceq $full }).Count
            $result = @{ name = [string]$p.Name; removed = ($remaining -eq 0); reboot_required = $false; code = 0 }
        } elseif ($key -cmatch '^msi:(user|machine|machine32):(\{[a-fA-F0-9]{8}(-[a-fA-F0-9]{4}){3}-[a-fA-F0-9]{12}\})$') {
            $scope = $Matches[1]; $code = $Matches[2]
            $product = Get-MsiItem $scope $code
            if (!$product -or $product.WindowsInstaller -ne 1 -or $product.SystemComponent -eq 1 -or $product.NoRemove -eq 1 -or [string]$product.DisplayName -cne [string]$request.name) { throw 'The selected MSI installation is no longer the same removable product' }
            $tool = Join-Path $env:OPENREVO_MANAGER_SYSTEM 'msiexec.exe'
            $job = Start-Process -FilePath $tool -ArgumentList @('/x', $code, '/norestart') -PassThru -Wait
            $remaining = Get-MsiItem $scope $code
            $result = @{
                name = [string]$product.DisplayName; removed = ($job.ExitCode -in @(0, 3010) -and $null -eq $remaining)
                reboot_required = ($job.ExitCode -eq 3010); code = [int]$job.ExitCode
            }
        } else { throw 'This installation has no supported MSI/MSIX removal identity' }
    }
    default { throw 'Unknown OpenRevo maintenance operation' }
}
ConvertTo-Json -InputObject $result -Compress -Depth 7
