$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
$warnings = [Collections.Generic.List[string]]::new()
function Get-EventFieldMap($item) {
    $map = @{}
    foreach ($field in ([xml]$item.ToXml()).Event.EventData.Data) {
        if ($field.Name) { $map[[string]$field.Name] = [string]$field.'#text' }
    }
    return $map
}
function Optional-Bool($text) {
    if ($text -in @('true', '1')) { return $true }
    if ($text -in @('false', '0')) { return $false }
    return $null
}
function Optional-NonNegative($text) {
    $number = [long]0
    if ([long]::TryParse($text, [ref]$number) -and $number -ge 0) { return $number }
    return $null
}
switch ($env:OPENREVO_MANAGER_QUERY) {
    'apps' {
        $rows = [Collections.Generic.List[object]]::new()
        try {
            foreach ($p in (Get-AppxPackage | Where-Object { !$_.IsFramework -and !$_.IsResourcePackage })) {
                $key = if (!$p.NonRemovable -and !$p.IsDevelopmentMode) { 'msix:' + $p.PackageFullName } else { $null }
                $rows.Add(@{name=[string]$p.Name; publisher=[string]$p.PublisherId; version=[string]$p.Version; kind='msix'; scope='user'; removal_key=$key; entry_id=[string]$p.PackageFullName})
            }
        } catch {
            $warnings.Add('AppX inventory unavailable; showing registered packaged Start apps where available: ' + $_.Exception.Message)
            try {
                foreach ($a in (Get-StartApps | Where-Object { $_.AppID -match '^[^!]+_[a-zA-Z0-9]{13}![^!]+$' })) {
                    $rows.Add(@{name=[string]$a.Name; publisher=''; version=''; kind='start_msix'; scope='user'; entry_id=[string]$a.AppID})
                }
            } catch { $warnings.Add('Packaged Start apps: ' + $_.Exception.Message) }
        }
        $data = @{ rows=@($rows | Sort-Object -Property { $_.name },{ $_.entry_id } | Select-Object -First 3000); warnings=$warnings.ToArray() }
    }
    'startup' {
        $rows = [Collections.Generic.List[object]]::new()
        foreach ($entry in @(
            @{base='HKLM:\Software\Microsoft\Windows\CurrentVersion'; scope='global'},
            @{base='HKLM:\Software\WOW6432Node\Microsoft\Windows\CurrentVersion'; scope='global32'},
            @{base='HKCU:\Software\Microsoft\Windows\CurrentVersion'; scope='user'}
        )) {
            foreach ($key in @('Run','RunOnce')) {
                if ($entry.scope -eq 'user' -and $key -eq 'Run') { continue }
                if (!(Test-Path -LiteralPath ($entry.base + '\' + $key))) { continue }
                try {
                    $values = Get-ItemProperty -LiteralPath ($entry.base + '\' + $key)
                    foreach ($item in $values.PSObject.Properties) {
                        if ($item.Name -in @('PSPath','PSParentPath','PSChildName','PSDrive','PSProvider')) { continue }
                        $rows.Add(@{name=[string]$item.Name; source=($entry.scope + ':' + $key); detail=[string]$item.Value; state='registered'})
                    }
                } catch { $warnings.Add('Startup registry: ' + $_.Exception.Message) }
            }
        }
        try {
            $folder = [Environment]::GetFolderPath('CommonStartup')
            if ($folder -and (Test-Path -LiteralPath $folder)) {
                foreach ($item in (Get-ChildItem -LiteralPath $folder -File)) {
                    if ($item.Name -eq 'desktop.ini') { continue }
                    $rows.Add(@{name=$item.Name; source='common-folder'; detail=$item.FullName; state='registered'})
                }
            }
        } catch { $warnings.Add('Common startup folder: ' + $_.Exception.Message) }
        try {
            foreach ($t in (Get-ScheduledTask)) {
                $start = @($t.Triggers | Where-Object {
                    $_.CimClass.CimClassName -in @('MSFT_TaskBootTrigger','MSFT_TaskLogonTrigger')
                })
                if (!$start.Count) { continue }
                $rows.Add(@{name=[string]$t.TaskName; source='task'; detail=[string]$t.TaskPath; state=[string]$t.State})
            }
        } catch { $warnings.Add('Task Scheduler: ' + $_.Exception.Message) }
        try {
            foreach ($s in (Get-CimInstance Win32_Service -Filter "StartMode='Auto'" -OperationTimeoutSec 5)) {
                $rows.Add(@{name=[string]$s.DisplayName; source='service'; detail=[string]$s.Name; state=[string]$s.State})
            }
        } catch { $warnings.Add('Windows services: ' + $_.Exception.Message) }
        $data = @{rows=@($rows | Select-Object -First 3000); warnings=$warnings.ToArray()}
    }
    'health' {
        $u = @()
        try {
            $searcher = (New-Object -ComObject Microsoft.Update.Session).CreateUpdateSearcher()
            $count = [Math]::Min([int]$searcher.GetTotalHistoryCount(), 64)
            if ($count -gt 0) {
                $u = @($searcher.QueryHistory(0, $count) | Where-Object {
                    [int]$_.Operation -eq 1 -and [int]$_.ResultCode -in @(2,3)
                } | Select-Object -First 12 | ForEach-Object {
                    @{ time_ms=([DateTimeOffset]([datetime]$_.Date)).ToUnixTimeMilliseconds(); title=[string]$_.Title; result=[int]$_.ResultCode; source='WUA' }
                })
            }
        } catch { $warnings.Add('Windows Update history: ' + $_.Exception.Message) }
        if (!$u.Count) {
            try {
                $u = @(Get-WinEvent -FilterHashtable @{ LogName='System'; ProviderName='Microsoft-Windows-WindowsUpdateClient'; Id=19; StartTime=(Get-Date).AddDays(-90) } -MaxEvents 12 |
                    Where-Object { $_.TimeCreated } | ForEach-Object {
                        $title = if ($_.Properties.Count -gt 0) { [string]$_.Properties[0].Value } else { '' }
                        @{ time_ms=([DateTimeOffset]$_.TimeCreated).ToUnixTimeMilliseconds(); title=$title; result=2; source='WindowsUpdateClient' }
                    })
            } catch { if ($_.FullyQualifiedErrorId -notmatch '^NoMatchingEventsFound') { $warnings.Add('Windows Update event fallback: ' + $_.Exception.Message) } }
        }
        $data = @{ updates=$u; warnings=$warnings.ToArray() }
    }
    'events' {
        $hours = switch ($env:OPENREVO_MANAGER_RANGE) { '24' {24}; '168' {168}; default {1} }
        $since = (Get-Date).AddHours(-$hours)
        $rules = @(
            @{ source='Display'; log='System'; id=4101; kind='display' },
            @{ source='Microsoft-Windows-WER-SystemErrorReporting'; log='System'; id=1001; kind='bugcheck' },
            @{ source='Microsoft-Windows-Kernel-Power'; log='System'; id=41; kind='power' },
            @{ source='Microsoft-Windows-Kernel-Power'; log='System'; id=506; kind='standby_enter' },
            @{ source='Microsoft-Windows-Kernel-Power'; log='System'; id=507; kind='standby_exit' },
            @{ source='Microsoft-Windows-Kernel-Power'; log='System'; id=172; kind='standby_network' },
            @{ source='Microsoft-Windows-Power-Troubleshooter'; log='System'; id=1; kind='system_wake' },
            @{ source='EventLog'; log='System'; id=6008; kind='shutdown' },
            @{ source='Application Error'; log='Application'; id=1000; kind='application' },
            @{ source='Application Hang'; log='Application'; id=1002; kind='hang' },
            @{ source='Microsoft-Windows-WindowsUpdateClient'; log='System'; id=19; kind='update' },
            @{ source='Microsoft-Windows-WindowsUpdateClient'; log='System'; id=20; kind='update_error' }
        )
        $rows = [Collections.Generic.List[object]]::new()
        foreach ($rule in $rules) {
            try {
                $f = @{ LogName=$rule.log; ProviderName=$rule.source; Id=$rule.id; StartTime=$since }
                foreach ($e in (Get-WinEvent -FilterHashtable $f -MaxEvents 48 -ErrorAction Stop)) {
                    $detail = ''
                    if ($e.Properties.Count -gt 0 -and $rule.kind -in @('application','hang','display','bugcheck','update','update_error')) {
                        $detail = [string]$e.Properties[0].Value
                        if ($detail.Length -gt 200) { $detail = $detail.Substring(0, 200) }
                    }
                    if (!$e.TimeCreated) { continue }
                    $standby = $null
                    if ($rule.kind -like 'standby_*' -or $rule.kind -eq 'system_wake') {
                        $fmap = Get-EventFieldMap $e
                        $detail = ([string]$e.Message -replace '\s+', ' ').Trim()
                        if ($detail.Length -gt 320) { $detail = $detail.Substring(0, 320) }
                        $standby = @{
                            reason_code=Optional-NonNegative $fmap['Reason']
                            entered=Optional-Bool $fmap['SleepEntered']
                            disconnected=Optional-Bool $fmap['DisconnectedStandby']
                            on_ac=Optional-Bool $fmap['PowerStateAc']
                            sleep_us=Optional-NonNegative $fmap['SleepDurationInUs']
                            screen_off_us=Optional-NonNegative $fmap['ScreenOffDurationInUs']
                            scenario=Optional-NonNegative $fmap['ScenarioInstanceIdV2']
                            boot=Optional-NonNegative $fmap['BootId']
                        }
                    }
                    $rows.Add(@{ time_ms=([DateTimeOffset]$e.TimeCreated).ToUnixTimeMilliseconds(); kind=$rule.kind; source=$rule.source;
                        event_id=[int]$e.Id; record=[long]$e.RecordId; detail=$detail; standby=$standby })
                }
            } catch {
                if ($_.FullyQualifiedErrorId -notmatch '^NoMatchingEventsFound') {
                    $warnings.Add($rule.source + '/' + $rule.id + ': ' + $_.Exception.Message)
                }
            }
        }
        $data=@{rows=@($rows | Sort-Object -Property { $_.time_ms } -Descending); warnings=$warnings.ToArray()}
    }
    default { throw 'Unknown local OpenRevo provider' }
}
ConvertTo-Json -InputObject $data -Compress -Depth 5
