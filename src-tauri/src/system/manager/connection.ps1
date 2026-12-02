$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
$warnings = [Collections.Generic.List[string]]::new()
$routesRead = $false
$interfacesRead = $false
$dnsRead = $false
$routes = @()
$profiles = @()
$dns = @()
$httpProxy = $null
$pac = $null
$metrics = @{}
try {
    foreach ($item in @(Get-NetIPInterface -ErrorAction Stop)) {
        $key = '{0}:{1}' -f $item.InterfaceIndex,([int]$item.AddressFamily)
        $metrics[$key] = [long]$item.InterfaceMetric
    }
} catch { $warnings.Add('IP interface metrics: ' + $_.Exception.Message) }
try {
    $routes = @(Get-NetRoute -PolicyStore ActiveStore -ErrorAction Stop |
        Where-Object { $_.DestinationPrefix -in @('0.0.0.0/0','::/0','0.0.0.0/1','128.0.0.0/1','::/1','8000::/1') } |
        ForEach-Object {
            $family = if ([int]$_.AddressFamily -eq 2) { 4 } else { 6 }
            $key = '{0}:{1}' -f $_.InterfaceIndex,([int]$_.AddressFamily)
            $iface = $metrics[$key]
            $metric = [long]$_.RouteMetric
            [pscustomobject]@{
                family=$family; prefix=[string]$_.DestinationPrefix; index=[int]$_.InterfaceIndex
                interface=[string]$_.InterfaceAlias; next_hop=[string]$_.NextHop; route_metric=$metric
                interface_metric=$iface
                total_metric=if($null -ne $iface) { $metric + $iface } else { $null }
            }
        } | Sort-Object -Property family,prefix,@{Expression={ if ($null -eq $_.total_metric) { [long]::MaxValue } else { $_.total_metric } }},index)
    $routesRead = $true
} catch { $warnings.Add('Active Windows routes: ' + $_.Exception.Message) }
try {
    $profiles = @(Get-NetConnectionProfile -ErrorAction Stop | ForEach-Object {
        @{ index=[int]$_.InterfaceIndex; interface=[string]$_.InterfaceAlias
           ipv4=[string]$_.IPv4Connectivity; ipv6=[string]$_.IPv6Connectivity }
    } | Select-Object -First 64)
    $interfacesRead = $true
} catch { $warnings.Add('Windows connectivity profiles: ' + $_.Exception.Message) }
try {
    $used = @($routes | Select-Object -ExpandProperty index -Unique) + @($profiles | ForEach-Object { $_.index })
    $dns = @(Get-DnsClientServerAddress -ErrorAction Stop | Where-Object {
        $_.ServerAddresses.Count -and $used -contains $_.InterfaceIndex
    } | Select-Object -First 64 | ForEach-Object {
        $family = if ([int]$_.AddressFamily -eq 2) { 4 } else { 6 }
        @{ index=[int]$_.InterfaceIndex; interface=[string]$_.InterfaceAlias; family=$family
           servers=@($_.ServerAddresses | Select-Object -First 8 | ForEach-Object { [string]$_ }) }
    })
    $dnsRead = $true
} catch { $warnings.Add('DNS server configuration: ' + $_.Exception.Message) }
try {
    $setting = Get-ItemProperty -LiteralPath 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Internet Settings'
    $httpProxy = ([int]$setting.ProxyEnable -ne 0)
    $pac = (![string]::IsNullOrWhiteSpace([string]$setting.AutoConfigURL))
} catch { $warnings.Add('User Windows proxy configuration: ' + $_.Exception.Message) }
$layers = [Collections.Generic.List[object]]::new()
foreach ($group in @($routes | Group-Object -Property index,family)) {
    $p = @($group.Group | Select-Object -ExpandProperty prefix)
    $v4 = ($p -contains '0.0.0.0/1' -and $p -contains '128.0.0.0/1')
    $v6 = ($p -contains '::/1' -and $p -contains '8000::/1')
    if ($v4 -or $v6) {
        $sample = $group.Group[0]
        $layers.Add(@{family=[int]$sample.family; index=[int]$sample.index; interface=[string]$sample.interface})
    }
}
$result = @{
    captured_ms=[DateTimeOffset]::Now.ToUnixTimeMilliseconds()
    routes=@($routes | Select-Object -First 64); route_total=$routes.Count; routes_read=$routesRead
    profiles=$profiles; profiles_read=$interfacesRead; dns=$dns; dns_read=$dnsRead
    proxy_manual=$httpProxy; proxy_pac=$pac; split_default=@($layers.ToArray()); warnings=$warnings.ToArray()
}
ConvertTo-Json -InputObject $result -Compress -Depth 6
