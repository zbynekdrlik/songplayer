# SongPlayer: apply the production PC profile (issue 255, lane 2).
#
# The owner's directive (12.10.2026): everything found and set by hand on PP
# and SNV is built into SongPlayer, so a reinstalled or new PC is never set
# up from memory. SongPlayer CHECKS the profile (lane 1: crates/sp-server
# prod_env*.rs, the HealthBar, the post-deploy gate
# e2e/post-deploy-environment.spec.ts); this script APPLIES it. SongPlayer
# itself never changes a system setting: this script does, while SongPlayer
# is stopped (every deploy runs it between the stop and the start, so an
# adapter restart costs nothing extra).
#
# What it applies, in this order (the evidence: .claude/rules/prod-environment.md):
#   1. Windows Update: policies NoAutoUpdate = 1 (...\WindowsUpdate\AU) and
#      ExcludeWUDriversInQualityUpdate = 1 (...\WindowsUpdate). A Windows
#      Update driver push would undo PP's NDIS driver swap (issue 233).
#      Issue 333: the Microsoft Store's automatic app updates off,
#      AutoDownload = 2 (HKLM\SOFTWARE\Policies\Microsoft\WindowsStore, the
#      key created when absent). NoAutoUpdate does not cover the Store: dsync
#      measured a Store update on PP (Microsoft.WindowsAppRuntime.2,
#      18.11.2026) as a 72-84 us clock disturbance.
#   2. MMCSS: SystemResponsiveness 0, NetworkThrottlingIndex 0xFFFFFFFF, the
#      Pro Audio task Priority 6 and Scheduling Category High (issue 210
#      part 2, .claude/rules/vban-out.md).
#   3. The SoundGrid adapter (only when the SoundGridProtocol service is
#      installed): the adapter whose MAC is <LocalLanPort> in
#      SoundGrid.Driver.preferences of the user SongPlayer runs as (the
#      SongPlayer scheduled task's principal; with no task yet, the user
#      running this script). *InterruptModeration 0, *FlowControl 0, and
#      where the driver has them *EEE / EnableGreenEthernet (GreenEthernet) /
#      PowerSavingMode (*PowerSavingMode) / GigaLite 0
#      (Set-NetAdapterAdvancedProperty), PnPCapabilities with bit 0x08
#      (NDIS_DEVICE_DISABLE_PM) set, then ONE adapter restart. Waves'
#      SoundGrid PC guide (5.11.2025); PP's values of 12.10.2026.
#   4. Power: the ACTIVE scheme's processor core parking minimum
#      (SUB_PROCESSOR CPMINCORES, AC) = 100 %, never another scheme (Waves'
#      guide; PP Bitsum Highest Performance 100, SNV High performance 100).
#   5. Defender (issue 233: Defender's scan of every
#      process SongPlayer launched made SoundGrid resync, A/B/A on PP), as
#      PP and SNV were set on 11.10.2026: Set-MpPreference
#      DisableRealtimeMonitoring / DisableBehaviorMonitoring /
#      DisableIOAVProtection / DisableScriptScanning true, MAPSReporting 0
#      (off), SubmitSamplesConsent 2 (never send); the policy keys
#      HKLM\SOFTWARE\Policies\Microsoft\Windows Defender\Real-Time Protection
#      Disable{RealtimeMonitoring,BehaviorMonitoring,OnAccessProtection,
#      ScanOnRealtimeEnable,IOAVProtection} = 1. The firewall is never
#      changed (issue 255, dstack#155, 10.11.2026): every profile off (a PC
#      with no Dante leg) or dstack's two-network standard holds (issue
#      322 / dstack#264: the generic group "dstack Dante leg"; issue 409:
#      with or without the group "dstack NDI off the Dante leg"), anything
#      else is a blocker. Tamper Protection blocks the Defender
#      changes: it is turned off by hand in Windows Security (Virus & threat
#      protection > Manage settings), and this script says so and fails.
#   6. Every wired adapter, USB ones included (issue 285, the owner's rule of
#      7.11.2026), not disabled, by dstack's NIC standard (issue 346: one
#      standard for every project, dstack docs/nic-standard.json fetched at
#      the dstack tag SongPlayer's crates pin, Get-ProdPcDstackTag): the two
#      every-NIC rules (eee, every_nic: EEE, flow control and power saving
#      off) written as REG_SZ in its class key where its driver offers the
#      keyword or a value is there (a keyword the driver does not offer
#      passes, as the standard says), PnPCapabilities with 0x08 (SongPlayer's
#      own rule), then ONE restart. On the adapter that carries a Dante leg
#      (issue 255, 11.11.2026; dstack docs/two-networks.md section 6) also
#      every value of its entry in the standard (matched by its first
#      hardware id), through its driver: a PC with no Dante leg passes,
#      nothing is set. A keyword the driver there does not offer is the
#      blocker dante_nic_driver_old naming the standard's driver (issue 337),
#      a Realtek adapter the standard has no entry for dante_nic_no_standard;
#      this script never installs a driver.
#   7. NDI (issue 416): reliable UDP off for the SENDERS of this PC,
#      ndi.rudp.send.enable = false in NDI's one settings file
#      (%ProgramData%\NDI\ndi-config.v1.json, shared by every NDI program
#      here, read at a program's start); every receiver then takes TCP by
#      itself. One key is set, the rest of the file stays (it holds the
#      operator's own settings), and its text is never logged or saved.
#   8. The notebook's own audio DSP (issue 432): Intel Smart Sound's bus
#      device disabled where there is one (PP; SNV has none), and with it the
#      notebook's speakers and microphones. Each time a program opened the
#      default sound device after a pause, its driver held CPU 0 for 7 ms and
#      the Dante output lost 5-6 blocks (resolume-pp, 28.12.2026: 3 of 3
#      with it on, 0 of 4 with it disabled).
# Not here: the NIC driver swap (lane 3), a radio (a PC may use it on purpose),
# CPU reservation (unmeasured), the Windows edition.
#
# How it works: READ the facts into one plain object, PLAN (Get-ProdPcPlan,
# pure: only what differs, in the order above), APPLY each action (one line
# per action, before -> after), RE-READ and verify every applied value; any
# error, mismatch or blocker (something the script cannot do for the
# operator, e.g. no SoundGrid port chosen) = a non-zero exit naming it. A
# second run plans nothing.
#
# Modes:
#   (default)          apply. Must run elevated (as Administrator).
#   -Plan              read and print the plan, change nothing, exit 0.
#   -Plan -FactsJson f -NicStandard s
#                      plan from a facts file instead of reading this PC,
#                      with dstack's NIC standard from the file s (the tests'
#                      fixtures; never used by a deploy).
#   -NicStandard s     read dstack's NIC standard from s (a path or a URL)
#                      instead of the pinned tag's copy on GitHub.
#   -SaveFacts f       also write the facts as read to f (JSON), e.g. to
#                      capture a box for a fixture.
# Exit codes: 0 done (or nothing to change), 1 failed, 2 wrong arguments,
# 3 not elevated / not Windows.
#
# A new or reinstalled PC (elevated Windows PowerShell):
#   irm https://raw.githubusercontent.com/zbynekdrlik/songplayer/main/scripts/setup-prod-pc.ps1 | iex
# iex passes no arguments; for the plan only, use the scriptblock form:
#   & ([scriptblock]::Create((irm https://raw.githubusercontent.com/zbynekdrlik/songplayer/main/scripts/setup-prod-pc.ps1))) -Plan
# Run either in a fresh window: the script sets strict mode in that session.
#
# A deploy step runs it in a child process (a throw never ends the step
# before SongPlayer is started again):
#   powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "$env:GITHUB_WORKSPACE\scripts\setup-prod-pc.ps1"
#
# Windows PowerShell 5.1 reads this file as cp1252: keep it ASCII.

param(
    [switch]$Plan,
    [string]$FactsJson = '',
    [string]$SaveFacts = '',
    [string]$NicStandard = ''
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

# ---------------------------------------------------------------------------
# Pure helpers (Linux-tested with Pester: scripts/tests/setup-prod-pc.Tests.ps1)
# ---------------------------------------------------------------------------

# A member of a facts object (a PSCustomObject from JSON, or a dictionary),
# found by its exact name (case ignored, never a wildcard: '*EEE' is a
# registry name); $null when it has none.
function Find-ProdPcMember {
    param($Object, [string]$Name)
    if ($null -eq $Object) { return $null }
    if ($Object -is [System.Collections.IDictionary]) {
        if ($Object.Contains($Name)) {
            return [pscustomobject]@{ Name = $Name; Value = $Object[$Name] }
        }
        return $null
    }
    foreach ($member in $Object.PSObject.Properties) {
        if ($member.Name -eq $Name) { return $member }
    }
    return $null
}

# A scalar field of a facts object ($null when absent).
function Get-ProdPcField {
    param($Object, [string]$Name)
    $member = Find-ProdPcMember -Object $Object -Name $Name
    if ($null -eq $member) { return $null }
    return $member.Value
}

# A list field of a facts object, its items emitted one by one (callers
# collect them with @(...)); nothing when absent or null.
function Get-ProdPcList {
    param($Object, [string]$Name)
    $member = Find-ProdPcMember -Object $Object -Name $Name
    if ($null -eq $member -or $null -eq $member.Value) { return }
    return $member.Value
}

# A number as a DWORD (0..4294967295), or $null when it is none. A DWORD the
# registry gave as a signed Int32 (0xFFFFFFFF reads -1) is taken as its
# unsigned value; a string must be decimal digits (lane 1's u32 parse).
function ConvertTo-ProdPcUInt32 {
    param($Value)
    if ($null -eq $Value -or $Value -is [bool]) { return $null }
    if ($Value -is [string]) {
        $text = $Value.Trim()
        if ($text -notmatch '^\+?[0-9]{1,10}$') { return $null }
        $number = [decimal]::Parse($text, [System.Globalization.CultureInfo]::InvariantCulture)
    } else {
        try { $number = [decimal]$Value } catch { return $null }
        if ($number -lt 0 -and $number -ge -2147483648) { $number = $number + 4294967296 }
    }
    if ($number -lt 0 -or $number -gt 4294967295 -or $number -ne [math]::Floor($number)) { return $null }
    return [uint32]$number
}

# A DWORD's 32 bits as the signed Int32 New-ItemProperty writes.
function ConvertTo-ProdPcInt32 {
    param($Value)
    $dword = ConvertTo-ProdPcUInt32 $Value
    if ($null -eq $dword) { throw "'$Value' is no DWORD" }
    return [BitConverter]::ToInt32([BitConverter]::GetBytes([uint32]$dword), 0)
}

# A MAC as 12 lowercase hex digits ('6c:24:08:e5:9c:91', '6C-24-08-E5-9C-91'
# and '6C2408E59C91' all read '6c2408e59c91'); $null for anything else.
# The same rule as lane 1's normalize_mac.
function ConvertTo-MacKey {
    param($Text)
    if ($null -eq $Text) { return $null }
    $hex = ([string]$Text).Trim() -replace '[:\-.]', ''
    if ($hex -notmatch '^[0-9a-fA-F]{12}$') { return $null }
    return $hex.ToLowerInvariant()
}

# A MAC as an operator reads it: 6c:24:08:e5:9c:91.
function Format-MacKey {
    param([string]$Mac)
    if ($Mac -notmatch '^[0-9a-f]{12}$') { return $Mac }
    return (($Mac -split '(..)' | Where-Object { $_ }) -join ':')
}

# The port the SoundGrid driver chose: <Configuration><LocalLanPort> of its
# preferences (lane 1's chosen_port): state 'set' with the MAC, 'unset' (no
# or an empty LocalLanPort), or 'unreadable' with why (not XML, no or two
# <Configuration>, a comment inside it, two ports, attributes, no MAC).
function Get-SoundGridPort {
    param([string]$Text)
    $unreadable = { param($why) [pscustomobject]@{ State = 'unreadable'; Mac = $null; Why = $why } }
    $document = New-Object System.Xml.XmlDocument
    $document.XmlResolver = $null
    try {
        $document.LoadXml($Text.TrimStart([char]0xFEFF))
    } catch {
        return (& $unreadable "the preferences are no XML ($($_.Exception.Message))")
    }
    $configurations = @($document.SelectNodes('//Configuration'))
    if ($configurations.Count -ne 1) {
        return (& $unreadable "$($configurations.Count) <Configuration> elements, not 1")
    }
    $configuration = $configurations[0]
    if (@($configuration.SelectNodes('.//comment()')).Count -gt 0) {
        return (& $unreadable 'a comment inside <Configuration>')
    }
    $ports = @($configuration.SelectNodes('.//LocalLanPort'))
    if ($ports.Count -eq 0) {
        return [pscustomobject]@{ State = 'unset'; Mac = $null; Why = 'no <LocalLanPort>' }
    }
    if ($ports.Count -gt 1) { return (& $unreadable '<LocalLanPort> twice') }
    if ($ports[0].Attributes.Count -gt 0) { return (& $unreadable '<LocalLanPort> with attributes') }
    $value = $ports[0].InnerText.Trim()
    if ($value -eq '') {
        return [pscustomobject]@{ State = 'unset'; Mac = $null; Why = 'an empty <LocalLanPort>' }
    }
    $mac = ConvertTo-MacKey $value
    if ($null -eq $mac) { return (& $unreadable "<LocalLanPort> '$value' is no MAC") }
    return [pscustomobject]@{ State = 'set'; Mac = $mac; Why = $null }
}

# The PnPCapabilities to write so that NDIS_DEVICE_DISABLE_PM (0x08) is set
# ("Allow the computer to turn off this device to save power" cleared), or
# $null when it already is. Missing, 0 or no number: 24 (0x18, what the
# adapter's Power Management tab writes); any other value keeps its bits
# and gets 0x08 too.
function Get-PnPCapabilitiesWanted {
    param($Value)
    if ($null -eq $Value) { return [uint32]24 }
    $number = ConvertTo-ProdPcUInt32 ([string]$Value)
    if ($null -eq $number -or $number -eq 0) { return [uint32]24 }
    if ((([int64]$number) -band ([int64]8)) -ne 0) { return $null }
    return [uint32](([int64]$number) -bor ([int64]8))
}

# The CPMINCORES AC index from `powercfg /qh SCHEME_CURRENT SUB_PROCESSOR
# CPMINCORES`: the English label, else the second-to-last hex value (the
# output always ends with the AC then the DC index, in any language).
function Get-PowercfgAcIndex {
    param([string]$Text)
    $label = [regex]::Match($Text, 'Current AC Power Setting Index:\s*0x([0-9a-fA-F]+)')
    if ($label.Success) { return [Convert]::ToUInt32($label.Groups[1].Value, 16) }
    $values = [regex]::Matches($Text, '0x([0-9a-fA-F]{8})')
    if ($values.Count -ge 2) { return [Convert]::ToUInt32($values[$values.Count - 2].Groups[1].Value, 16) }
    return $null
}

# The registry values the profile sets, in the plan's order (Windows Update,
# the Store, MMCSS, Defender's policy keys). The read reads exactly these.
function Get-ProdPcRegistryWants {
    $wu = 'HKLM:\SOFTWARE\Policies\Microsoft\Windows\WindowsUpdate'
    $store = 'HKLM:\SOFTWARE\Policies\Microsoft\WindowsStore'
    $mm = 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Multimedia\SystemProfile'
    $pa = "$mm\Tasks\Pro Audio"
    $rtp = 'HKLM:\SOFTWARE\Policies\Microsoft\Windows Defender\Real-Time Protection'
    $whyWu = 'a Windows Update driver push would undo the NDIS driver swap (issues 233, 255)'
    $whyStore = 'a Store app update disturbed the clock, NoAutoUpdate does not cover the Store (issue 333)'
    $whyMm = 'MMCSS Pro Audio for the audio threads (issue 210 part 2)'
    $whyDef = 'Defender scanned every process SongPlayer launched: SoundGrid resyncs (issue 233)'
    $want = {
        param($area, $path, $name, $type, $wanted, $reason)
        [pscustomobject]@{ Area = $area; Path = $path; Name = $name; Type = $type; Wanted = $wanted; Reason = $reason }
    }
    & $want 'windows_update' "$wu\AU" 'NoAutoUpdate' 'DWord' ([uint32]1) $whyWu
    & $want 'windows_update' $wu 'ExcludeWUDriversInQualityUpdate' 'DWord' ([uint32]1) $whyWu
    & $want 'windows_store' $store 'AutoDownload' 'DWord' ([uint32]2) $whyStore
    & $want 'mmcss' $mm 'SystemResponsiveness' 'DWord' ([uint32]0) $whyMm
    & $want 'mmcss' $mm 'NetworkThrottlingIndex' 'DWord' ([uint32]4294967295) $whyMm
    & $want 'mmcss' $pa 'Priority' 'DWord' ([uint32]6) $whyMm
    & $want 'mmcss' $pa 'Scheduling Category' 'String' 'High' $whyMm
    foreach ($name in @('DisableRealtimeMonitoring', 'DisableBehaviorMonitoring', 'DisableOnAccessProtection', 'DisableScanOnRealtimeEnable', 'DisableIOAVProtection')) {
        & $want 'defender_policy' $rtp $name 'DWord' ([uint32]1) $whyDef
    }
}

# Defender's preferences (Set-MpPreference), in the plan's order.
function Get-ProdPcDefenderWants {
    $why = 'Defender scanned every process SongPlayer launched: SoundGrid resyncs (issue 233)'
    foreach ($name in @('DisableRealtimeMonitoring', 'DisableBehaviorMonitoring', 'DisableIOAVProtection', 'DisableScriptScanning')) {
        [pscustomobject]@{ Name = $name; Wanted = $true; Reason = $why }
    }
    [pscustomobject]@{ Name = 'MAPSReporting'; Wanted = [uint32]0; Reason = "$why; MAPS reporting off" }
    [pscustomobject]@{ Name = 'SubmitSamplesConsent'; Wanted = [uint32]2; Reason = "$why; never send samples" }
}

# The SoundGrid adapter's settings (lane 1's keywords: the first name that
# exists is the setting's; a required one the driver lacks is a blocker).
function Get-ProdPcNicGroups {
    $why = "Waves' SoundGrid PC guide"
    [pscustomobject]@{ Setting = 'interrupt_moderation'; Keywords = @('*InterruptModeration'); Required = $true; Reason = $why }
    [pscustomobject]@{ Setting = 'flow_control'; Keywords = @('*FlowControl'); Required = $true; Reason = $why }
    [pscustomobject]@{ Setting = 'eee'; Keywords = @('*EEE'); Required = $false; Reason = "$why (EEE breaks SoundGrid's sync)" }
    [pscustomobject]@{ Setting = 'green_ethernet'; Keywords = @('EnableGreenEthernet', 'GreenEthernet'); Required = $false; Reason = $why }
    [pscustomobject]@{ Setting = 'power_saving'; Keywords = @('PowerSavingMode', '*PowerSavingMode'); Required = $false; Reason = $why }
    [pscustomobject]@{ Setting = 'gigalite'; Keywords = @('GigaLite'); Required = $false; Reason = $why }
}

# ---------------------------------------------------------------------------
# dstack's NIC standard (issue 346, the owner 20.11.2026: one Realtek NIC
# standard for every project, never a copy per project). The file is
# dstack's docs/nic-standard.json at the dstack tag SongPlayer's crates pin
# (crates/sp-server/Cargo.toml: scripts/tests/test_setup_prod_pc_dstack_tag.py
# fails CI when the two differ); the gate reads the same file embedded in the
# pinned crate. Nothing of it is copied here.
# ---------------------------------------------------------------------------

# The dstack tag the standard is read at (the same as the crates' pin).
function Get-ProdPcDstackTag {
    return 'v1.9.1'
}

# The sha256 of that file at that tag (the fixture's: the gate's Rust test
# keeps the fixture byte-equal to the file the pinned crate embeds, and
# scripts/tests/test_setup_prod_pc_dstack_tag.py keeps this hash the
# fixture's). A tag is a name that can move; a fetched file with another
# hash is refused, so the script never sets a standard the gate does not
# judge by.
function Get-ProdPcNicStandardSha256 {
    return '7a54b79aae9844c5df642975b53c68f36913ca11d18f4cac7b5f239178563707'
}

function Get-ProdPcNicStandardUrl {
    return "https://raw.githubusercontent.com/zbynekdrlik/dstack/$(Get-ProdPcDstackTag)/docs/nic-standard.json"
}

# The standard from its text; a shape this script does not know throws
# (never "nothing to set").
function ConvertFrom-ProdPcNicStandard {
    param([string]$Text)
    $standard = $Text | ConvertFrom-Json
    if ([string](Get-ProdPcField $standard 'schema') -ne 'dstack-nic-standard/2') {
        throw "dstack's NIC standard has the schema '$(Get-ProdPcField $standard 'schema')', not dstack-nic-standard/2"
    }
    foreach ($rule in @('eee', 'every_nic')) {
        $windows = Get-ProdPcField (Get-ProdPcField $standard $rule) 'windows'
        if (@(Get-ProdPcList $windows 'keywords').Count -eq 0 -or @(Get-ProdPcList $windows 'off').Count -eq 0) {
            throw "dstack's NIC standard has no $rule rule with Windows keywords and off values"
        }
    }
    if (@(Get-ProdPcList $standard 'adapters').Count -eq 0) { throw "dstack's NIC standard has no adapters" }
    return $standard
}

# The standard's two every-NIC rules (eee, then every_nic), one row per
# Windows keyword (each once) with its rule's off values: on every wired
# adapter, at a value in Off where its driver offers the keyword.
function Get-ProdPcWiredRules {
    param($Standard)
    $seen = @{}
    foreach ($rule in @('eee', 'every_nic')) {
        $windows = Get-ProdPcField (Get-ProdPcField $Standard $rule) 'windows'
        $off = @(Get-ProdPcList $windows 'off' | ForEach-Object { [string]$_ })
        foreach ($keyword in @(Get-ProdPcList $windows 'keywords')) {
            $key = ([string]$keyword).ToLowerInvariant()
            if ($seen.ContainsKey($key)) { continue }
            $seen[$key] = $true
            [pscustomobject]@{ Keyword = [string]$keyword; Off = $off; Rule = $rule }
        }
    }
}

# The standard's Windows entry for a hardware id (an entry's match is a
# prefix of the device's first hardware id, any case), $null with none.
function Find-ProdPcNicEntry {
    param($Standard, [string]$HardwareId)
    $id = $HardwareId.Trim().ToUpperInvariant()
    if ($id -eq '') { return $null }
    foreach ($entry in @(Get-ProdPcList $Standard 'adapters')) {
        if ([string](Get-ProdPcField $entry 'os') -ne 'windows') { continue }
        foreach ($prefix in @(Get-ProdPcList (Get-ProdPcField $entry 'match') 'hardware_id')) {
            if ($id.StartsWith(([string]$prefix).ToUpperInvariant(), [System.StringComparison]::Ordinal)) { return $entry }
        }
    }
    return $null
}

# A Realtek adapter, as dstack's checker knows one (dstack lso.rs realtek(),
# the gate's own test): by its hardware id (USB, PCI, or Realtek's own
# virtual adapters), or a description or driver provider (the class key's
# ProviderName) naming Realtek (a hardware id that was not read leaves the
# PnP device id, which may name neither): the standard covers every one.
function Test-ProdPcRealtek {
    param([string]$HardwareId, [string]$Description = '', [string]$Provider = '')
    if ($HardwareId.Trim() -match '^(USB\\VID_0BDA&|PCI\\VEN_10EC&|RTK_)') { return $true }
    return ($Description -match 'Realtek' -or $Provider -match 'Realtek')
}

# An entry's registry values this script sets (the gate's own choice,
# prod_env_nic_standard.rs): every status but report, the normal profile,
# never the negotiated link (link:speed, link:duplex: no registry value).
# Each: Keyword, Expected (a list, any passes), Compare (equals, bits,
# contains), AbsentPasses.
function Get-ProdPcEntryValues {
    param($Entry)
    foreach ($value in @(Get-ProdPcList $Entry 'values')) {
        $key = [string](Get-ProdPcField $value 'key')
        $status = Get-ProdPcField $value 'status'
        $profileName = Get-ProdPcField $value 'profile'
        if ($status -eq 'report') { continue }
        if ($null -ne $profileName -and $profileName -ne 'normal') { continue }
        if ($key.StartsWith('link:')) { continue }
        $compare = Get-ProdPcField $value 'compare'
        if ($null -eq $compare) { $compare = 'equals' }
        if ($compare -notin @('equals', 'bits', 'contains')) { throw "dstack's NIC standard: $key compares by '$compare'" }
        $expected = @(Get-ProdPcList $value 'expected' | ForEach-Object { [string]$_ })
        if ($expected.Count -eq 0) { throw "dstack's NIC standard: $key has no expected value" }
        [pscustomobject]@{ Keyword = $key; Expected = $expected; Compare = $compare; AbsentPasses = ((Get-ProdPcField $value 'absent') -eq 'pass') }
    }
}

# Whether a value holds an entry's want (trimmed, any case; bits: every bit
# of an expected number set).
function Test-ProdPcEntryValueHolds {
    param($Want, [string]$Value)
    $text = $Value.Trim()
    foreach ($expected in $Want.Expected) {
        switch ($Want.Compare) {
            'equals' { if ($text -ieq $expected.Trim()) { return $true } }
            'contains' { if ($text.ToLowerInvariant().Contains($expected.Trim().ToLowerInvariant())) { return $true } }
            'bits' {
                $number = ConvertTo-ProdPcUInt32 $text
                $bits = ConvertTo-ProdPcUInt32 $expected
                if ($null -ne $number -and $null -ne $bits -and ($number -band $bits) -eq $bits) { return $true }
            }
        }
    }
    return $false
}

# The drivers an entry allows, for the operator (ASCII: "ovladac <file>
# <min_version> alebo novsi / ... (<chip>)").
function Format-ProdPcEntryDrivers {
    param($Entry)
    $allowed = @(Get-ProdPcList (Get-ProdPcField $Entry 'driver') 'allowed' | ForEach-Object {
            $min = Get-ProdPcField $_ 'min_version'
            if ($null -ne $min) { "$(Get-ProdPcField $_ 'file') $min alebo novsi" } else { [string](Get-ProdPcField $_ 'file') }
        })
    return "ovladac $($allowed -join ' / ') ($(Get-ProdPcField $Entry 'chip'))"
}

# An adapter's first hardware id (the fact hardware_id), else its PnP device
# id (an older capture; a USB or PCI instance id starts with its hardware id).
function Get-ProdPcHardwareId {
    param($Adapter)
    $id = [string](Get-ProdPcField $Adapter 'hardware_id')
    if ($id.Trim() -ne '') { return $id }
    return [string](Get-ProdPcField $Adapter 'pnp_device_id')
}

# Every keyword the standard names on Windows (the every-NIC rules and every
# entry's values): what the read takes from each adapter's class key.
function Get-ProdPcStandardKeywords {
    param($Standard)
    $keywords = New-Object System.Collections.Generic.List[string]
    foreach ($rule in @(Get-ProdPcWiredRules $Standard)) { $keywords.Add($rule.Keyword) }
    foreach ($entry in @(Get-ProdPcList $Standard 'adapters')) {
        if ([string](Get-ProdPcField $entry 'os') -ne 'windows') { continue }
        foreach ($value in @(Get-ProdPcList $entry 'values')) {
            $key = [string](Get-ProdPcField $value 'key')
            if (-not $key.StartsWith('link:') -and -not $keywords.Contains($key)) { $keywords.Add($key) }
        }
    }
    return $keywords.ToArray()
}

# The standard the plan judges by: the facts' nic_standard (Invoke-ProdPcSetup
# adds it after the read; it is never part of a -SaveFacts capture).
function Get-ProdPcFactsStandard {
    param($Facts)
    $standard = Get-ProdPcField $Facts 'nic_standard'
    if ($null -eq $standard) { throw "dstack's NIC standard was not read (the facts carry no nic_standard)" }
    return $standard
}

# Whether this PC has a Dante leg: the facts' dante_leg, read as the Dante
# network adapter Dante70 being present (dstack's two-network standard: the
# leg its firewall group is bound to). The values of the leg adapter's entry
# in dstack's NIC standard (its transmit queue among them) are dstack's
# Dante tuning, so they apply only there (issue 255, 11.11.2026, the owner:
# Dante is one audio path, a PC without it passes clean; PP had no Dante leg
# then). SongPlayer's own check asks the same of an enabled Dante
# output (prod_env_network.rs has_leg, which leg_carriers and issue 340's
# firewall rule share). Facts with no dante_leg (an
# older capture) read as no leg.
function Test-ProdPcDanteLeg {
    param($Facts)
    $leg = Get-ProdPcField $Facts 'dante_leg'
    return ($leg -is [bool] -and $leg)
}

# The GUID of the physical adapter that carries the Dante leg ($null with no
# leg, or none found): the leg's own adapter (one named Dante70), else,
# behind the Dante70 VLAN, the one physical adapter that is Up (dstack's
# standard: a PC with a Dante leg has exactly one). SongPlayer's own check
# picks the same adapter (prod_env_network.rs leg_carriers).
function Get-ProdPcDanteCarrier {
    param($Facts)
    if (-not (Test-ProdPcDanteLeg $Facts)) { return $null }
    $adapters = @(Get-ProdPcList $Facts 'adapters')
    $own = @($adapters | Where-Object { [string](Get-ProdPcField $_ 'name') -eq 'Dante70' })
    if ($own.Count -eq 1) { return [string](Get-ProdPcField $own[0] 'guid') }
    $up = @($adapters | Where-Object { [string](Get-ProdPcField $_ 'status') -eq 'Up' })
    if ($up.Count -eq 1) { return [string](Get-ProdPcField $up[0] 'guid') }
    return $null
}

# Whether an adapter's driver offers a keyword: an entry of its class key's
# Ndi\Params (the adapter's driver_keywords). Not read (null, an older
# capture): taken as offered, so setting it through the driver reports its
# own error. On the adapter carrying the Dante leg a driver that does not
# offer a value of its entry is not the standard's (issue 337,
# Get-ProdPcEntryLacking).
function Test-ProdPcDriverOffers {
    param($Adapter, [string]$Keyword)
    $member = Find-ProdPcMember -Object $Adapter -Name 'driver_keywords'
    if ($null -eq $member -or $null -eq $member.Value) { return $true }
    return (@($member.Value | Where-Object { ([string]$_).Trim() -eq $Keyword }).Count -gt 0)
}

# The entry's keywords the adapter's driver does not offer and the standard
# does not let be absent (issue 337: Microsoft's inbox RTL8156 driver
# 11.4.211.2022 offers no transmit-queue keyword and ran a 3 / 18 queue,
# 6400-9700 late Dante packets in a busy minute, issue 334).
function Get-ProdPcEntryLacking {
    param($Adapter, $Values)
    return @($Values | Where-Object { -not $_.AbsentPasses -and -not (Test-ProdPcDriverOffers -Adapter $Adapter -Keyword $_.Keyword) } | ForEach-Object { $_.Keyword })
}

# Whether a registry fact holds what a want sets: a DWORD of that value (a
# value of another type does not), or a string that reads the same with
# case and padding ignored (lane 1's rule for Scheduling Category).
function Test-ProdPcRegistryHolds {
    param($Want, $Fact)
    if ($null -eq $Fact) { return $false }
    $kind = [string](Get-ProdPcField $Fact 'kind')
    $value = Get-ProdPcField $Fact 'value'
    if ($Want.Type -eq 'DWord') {
        if ($kind -ne 'DWord') { return $false }
        $number = ConvertTo-ProdPcUInt32 $value
        return ($null -ne $number -and $number -eq [uint32]$Want.Wanted)
    }
    if ($kind -ne 'String' -and $kind -ne 'ExpandString') { return $false }
    return (([string]$value).Trim() -ieq [string]$Want.Wanted)
}

# A registry fact as the plan shows it: '(none)', the value, or the value
# and its type when the type is not the one wanted.
function Format-ProdPcRegistryFact {
    param($Want, $Fact)
    $kind = [string](Get-ProdPcField $Fact 'kind')
    if ($null -eq $Fact -or $kind -eq '') { return '(none)' }
    $value = Get-ProdPcField $Fact 'value'
    if ($kind -ne $Want.Type) { return "$value ($kind)" }
    return "$value"
}

# The registry fact the read recorded for a path and a value name.
function Find-ProdPcRegistryFact {
    param($Facts, [string]$Path, [string]$Name)
    foreach ($entry in @(Get-ProdPcList $Facts 'registry')) {
        if ((Get-ProdPcField $entry 'path') -eq $Path -and (Get-ProdPcField $entry 'name') -eq $Name) {
            return $entry
        }
    }
    return $null
}

# One planned action. Area + Name (+ the adapter) identify it; Current and
# Wanted are what the log shows; Kind and the rest say how to apply it.
function New-ProdPcAction {
    param([string]$Area, [string]$Name, $Current, $Wanted, [string]$Reason, [string]$Kind, [hashtable]$Target = @{})
    $action = [ordered]@{
        Area = $Area; Name = $Name; Current = $Current; Wanted = $Wanted; Reason = $Reason; Kind = $Kind
        Path = $null; Type = $null; Adapter = $null; AdapterGuid = $null
    }
    foreach ($key in @($Target.Keys)) { $action[$key] = $Target[$key] }
    return [pscustomobject]$action
}

# Something the script cannot do for the operator: a code (lane 1's
# problem code where there is one) and its text.
function New-ProdPcBlocker {
    param([string]$Code, [string]$Text, [string]$AdapterGuid = '', [string]$Keyword = '')
    return [pscustomobject]@{ Code = $Code; Text = $Text; AdapterGuid = $AdapterGuid; Keyword = $Keyword }
}

# The adapters with a MAC: those whose current address is it, else those
# whose permanent address is it (lane 1: the current address first).
function Find-ProdPcAdapterByMac {
    param($Adapters, [string]$Mac)
    $current = @()
    $permanent = @()
    foreach ($adapter in @($Adapters)) {
        if ((ConvertTo-MacKey (Get-ProdPcField $adapter 'mac')) -eq $Mac) {
            $current += $adapter
        } elseif ((ConvertTo-MacKey (Get-ProdPcField $adapter 'permanent_mac')) -eq $Mac) {
            $permanent += $adapter
        }
    }
    if ($current.Count -gt 0) { return $current }
    return $permanent
}

# The SoundGrid adapter's actions and blockers.
function Add-ProdPcSoundGridReview {
    param($Facts, $Actions, $Blockers)
    $soundgrid = Get-ProdPcField $Facts 'soundgrid'
    if ($true -ne (Get-ProdPcField $soundgrid 'installed')) { return }
    $why = Get-ProdPcField $soundgrid 'preferences_error'
    $text = Get-ProdPcField $soundgrid 'preferences'
    $unsetText = 'SoundGrid nema zvoleny sietovy port - nastav ho v SoundGrid Studio / ovladaci (this script cannot choose the port for the operator)'
    if ($null -ne $why) {
        $Blockers.Add((New-ProdPcBlocker 'unreadable:soundgrid' "SoundGrid's preferences could not be read: $why"))
        return
    }
    if ($null -eq $text) {
        $Blockers.Add((New-ProdPcBlocker 'soundgrid_port_unset' "$unsetText; no file $(Get-ProdPcField $soundgrid 'preferences_path')"))
        return
    }
    $port = Get-SoundGridPort ([string]$text)
    if ($port.State -eq 'unreadable') {
        $Blockers.Add((New-ProdPcBlocker 'unreadable:soundgrid' "SoundGrid's preferences: $($port.Why)"))
        return
    }
    if ($port.State -eq 'unset') {
        $Blockers.Add((New-ProdPcBlocker 'soundgrid_port_unset' "$unsetText; $($port.Why)"))
        return
    }
    $found = @(Find-ProdPcAdapterByMac -Adapters @(Get-ProdPcList $soundgrid 'adapters') -Mac $port.Mac)
    $shown = Format-MacKey $port.Mac
    if ($found.Count -eq 0) {
        $Blockers.Add((New-ProdPcBlocker 'soundgrid_port_missing' "sietova karta s MAC $shown, ktoru ma ovladac SoundGrid zvolenu ako port, sa nenasla"))
        return
    }
    if ($found.Count -gt 1) {
        $Blockers.Add((New-ProdPcBlocker 'unreadable:soundgrid' "$($found.Count) adapters have SoundGrid's MAC $shown"))
        return
    }
    $adapter = $found[0]
    $name = [string](Get-ProdPcField $adapter 'name')
    $guid = [string](Get-ProdPcField $adapter 'guid')
    $settings = Get-ProdPcField $adapter 'settings'
    $classKey = Get-ProdPcField $adapter 'class_key'
    if ($null -eq $settings -or $null -eq $classKey) {
        $Blockers.Add((New-ProdPcBlocker 'unreadable:soundgrid_nic' "the SoundGrid adapter '$name' ($guid) has no instance in the network class"))
        return
    }
    $target = @{ Adapter = $name; AdapterGuid = $guid; Path = $classKey }
    foreach ($group in @(Get-ProdPcNicGroups)) {
        $keyword = $null
        foreach ($candidate in $group.Keywords) {
            if ($null -ne (Find-ProdPcMember -Object $settings -Name $candidate)) { $keyword = $candidate; break }
        }
        if ($null -eq $keyword) {
            if ($group.Required) {
                $Blockers.Add((New-ProdPcBlocker "soundgrid_nic_setting:$($group.Setting)" "sietova karta SoundGrid '$name': nastavenie $($group.Keywords[0]) chyba - its driver does not offer it, so it cannot be turned off" -AdapterGuid $guid -Keyword $group.Keywords[0]))
            }
            continue
        }
        $value = ([string](Get-ProdPcField $settings $keyword)).Trim()
        $number = ConvertTo-ProdPcUInt32 $value
        if ($null -ne $number -and $number -eq 0) { continue }
        $Actions.Add((New-ProdPcAction -Area 'soundgrid_nic' -Name $keyword -Current $value -Wanted '0' -Reason $group.Reason -Kind 'nic_keyword' -Target $target))
    }
    $pnp = Get-ProdPcField $settings 'PnPCapabilities'
    $pnpWanted = Get-PnPCapabilitiesWanted $pnp
    if ($null -ne $pnpWanted) {
        $current = if ($null -eq $pnp) { '(none)' } else { ([string]$pnp).Trim() }
        $Actions.Add((New-ProdPcAction -Area 'soundgrid_nic' -Name 'PnPCapabilities' -Current $current -Wanted $pnpWanted -Reason "Windows must never turn the SoundGrid adapter off (Waves' guide)" -Kind 'nic_pnp' -Target $target))
    }
}

# Every wired adapter's actions and blockers (issue 285, by dstack's NIC
# standard since issue 346). What the SoundGrid review already acts on is not
# acted on twice, and a keyword it blocked on (its driver lacks a required
# one) is never written around. An adapter that is disabled or not present
# (unplugged) is left alone, as the gate does.
function Add-ProdPcEveryNicReview {
    param($Facts, $Actions, $Blockers)
    $standard = Get-ProdPcFactsStandard $Facts
    $rules = @(Get-ProdPcWiredRules $standard)
    $carrier = Get-ProdPcDanteCarrier $Facts
    foreach ($adapter in @(Get-ProdPcList $Facts 'adapters')) {
        if ([string](Get-ProdPcField $adapter 'media') -ne '802.3') { continue }
        if ([string](Get-ProdPcField $adapter 'status') -in @('Disabled', 'Not Present')) { continue }
        $name = [string](Get-ProdPcField $adapter 'name')
        $guid = [string](Get-ProdPcField $adapter 'guid')
        $settings = Get-ProdPcField $adapter 'settings'
        $classKey = Get-ProdPcField $adapter 'class_key'
        if ($null -eq $settings -or $null -eq $classKey) {
            $Blockers.Add((New-ProdPcBlocker 'unreadable:wired_nic' "the adapter '$name' ($guid) has no instance in the network class"))
            continue
        }
        $target = @{ Adapter = $name; AdapterGuid = $guid; Path = $classKey; Type = 'String' }
        $taken = @{}
        foreach ($action in $Actions) {
            if ($action.AdapterGuid -eq $guid) { $taken[$action.Name] = $true }
        }
        foreach ($blocker in $Blockers) {
            if ($blocker.AdapterGuid -eq $guid -and $blocker.Keyword) { $taken[$blocker.Keyword] = $true }
        }
        # The two every-NIC rules: a keyword the driver does not offer and
        # the registry does not hold passes (the standard's every_nic); one
        # there is written in the class key, offered or not (the old
        # undeclared values written before issue 346 are kept at 0). On the
        # adapter carrying the Dante leg a keyword its entry names too with
        # absent fail is written whether offered or not (dstack#551: the
        # entry's absent decides, absent = no value written).
        $legShared = @()
        if ($guid -eq $carrier) {
            $legEntry = Find-ProdPcNicEntry -Standard $standard -HardwareId (Get-ProdPcHardwareId $adapter)
            if ($null -ne $legEntry) {
                $legWants = @(Get-ProdPcEntryValues $legEntry)
                $legShared = @($legWants | Where-Object { -not $_.AbsentPasses } | ForEach-Object { $_.Keyword })
                # The rule's off value is what is written: it must hold the
                # entry too (the gate judges both there), never a value the
                # gate would refuse.
                foreach ($rule in $rules) {
                    foreach ($want in @($legWants | Where-Object { $_.Keyword -eq $rule.Keyword })) {
                        if (-not (Test-ProdPcEntryValueHolds -Want $want -Value $rule.Off[0])) {
                            throw "dstack's NIC standard: $($rule.Keyword) is $($rule.Off[0]) by $($rule.Rule) but the entry wants '$($want.Expected -join "' or '")'"
                        }
                    }
                }
            }
        }
        foreach ($rule in $rules) {
            $keyword = $rule.Keyword
            if ($taken.ContainsKey($keyword)) { continue }
            $member = Find-ProdPcMember -Object $settings -Name $keyword
            if ($null -eq $member -and $legShared -notcontains $keyword -and -not (Test-ProdPcDriverOffers -Adapter $adapter -Keyword $keyword)) { continue }
            $value = if ($null -ne $member) { ([string]$member.Value).Trim() } else { '(none)' }
            if ($null -ne $member -and @($rule.Off | Where-Object { $_ -ieq $value }).Count -gt 0) { continue }
            $Actions.Add((New-ProdPcAction -Area 'nic' -Name $keyword -Current $value -Wanted $rule.Off[0] -Reason "dstack's NIC standard, $($rule.Rule) on every wired adapter (issue 285 / 346)" -Kind 'nic_value' -Target $target))
        }
        $pnp = Get-ProdPcField $settings 'PnPCapabilities'
        $pnpWanted = Get-PnPCapabilitiesWanted $pnp
        if ($null -ne $pnpWanted -and -not $taken.ContainsKey('PnPCapabilities')) {
            $current = if ($null -eq $pnp) { '(none)' } else { ([string]$pnp).Trim() }
            $Actions.Add((New-ProdPcAction -Area 'nic' -Name 'PnPCapabilities' -Current $current -Wanted $pnpWanted -Reason 'Windows never turns a network adapter off (the owner, issue 285)' -Kind 'nic_pnp' -Target $target))
        }
        if ($guid -ne $carrier) { continue }
        Add-ProdPcLegEntryReview -Adapter $adapter -Standard $standard -Rules $rules -Taken $taken -Target $target -Actions $Actions -Blockers $Blockers
    }
}

# The adapter carrying the Dante leg: every value of its entry in dstack's
# NIC standard that the every-NIC rules and PnPCapabilities do not already
# set (the gate judges the same, prod_env_audio_wired.rs), through its
# driver (Set-NetAdapterAdvancedProperty checks the value's range), after
# every other value of the adapter so its one restart covers them. Issue 337:
# a keyword the driver does not offer is never set (nothing shows the driver
# reads it, whatever the registry holds): the driver is not the standard's,
# and installing one is the operator's. A Realtek adapter with no entry is
# the operator's too (dstack measures one and adds it).
function Add-ProdPcLegEntryReview {
    param($Adapter, $Standard, $Rules, $Taken, $Target, $Actions, $Blockers)
    $name = [string](Get-ProdPcField $Adapter 'name')
    $guid = [string](Get-ProdPcField $Adapter 'guid')
    $settings = Get-ProdPcField $Adapter 'settings'
    $hardwareId = Get-ProdPcHardwareId $Adapter
    $entry = Find-ProdPcNicEntry -Standard $Standard -HardwareId $hardwareId
    if ($null -eq $entry) {
        if (Test-ProdPcRealtek -HardwareId $hardwareId -Description ([string](Get-ProdPcField $Adapter 'description')) -Provider ([string](Get-ProdPcField $Adapter 'provider_name'))) {
            $Blockers.Add((New-ProdPcBlocker 'dante_nic_no_standard' "sietova karta '$name' nesie Dante a standard sietovych kariet (dstack) pre jej cip ($hardwareId) nema zaznam - dstack ju musi zmerat a doplnit" -AdapterGuid $guid))
        }
        return
    }
    $listed = @($Rules | ForEach-Object { $_.Keyword }) + @('PnPCapabilities')
    $values = @(Get-ProdPcEntryValues $entry | Where-Object { $listed -notcontains $_.Keyword -and -not $Taken.ContainsKey($_.Keyword) })
    $lacking = @(Get-ProdPcEntryLacking -Adapter $Adapter -Values $values)
    if ($lacking.Count -gt 0) {
        $Blockers.Add((New-ProdPcBlocker 'dante_nic_driver_old' "sietova karta '$name' nesie Dante a jej ovladac nie je podla standardu sietovych kariet (dstack): neponuka $($lacking -join ', ') - nainstaluj $(Format-ProdPcEntryDrivers $entry) (this script never installs a driver)" -AdapterGuid $guid))
    }
    foreach ($want in $values) {
        if ($lacking -contains $want.Keyword) { continue }
        if (-not (Test-ProdPcDriverOffers -Adapter $Adapter -Keyword $want.Keyword)) { continue }
        $member = Find-ProdPcMember -Object $settings -Name $want.Keyword
        if ($null -eq $member -and $want.AbsentPasses) { continue }
        $value = if ($null -ne $member) { ([string]$member.Value).Trim() } else { '(none)' }
        if ($null -ne $member -and (Test-ProdPcEntryValueHolds -Want $want -Value $value)) { continue }
        if ($want.Compare -eq 'contains') {
            $Blockers.Add((New-ProdPcBlocker "wired_nic_value:$($want.Keyword)" "sietova karta '$name': $($want.Keyword) je '$value', standard chce hodnotu s '$($want.Expected -join "' alebo '")' - nastav ju rucne" -AdapterGuid $guid -Keyword $want.Keyword))
            continue
        }
        $wanted = $want.Expected[0]
        if ($want.Compare -eq 'bits') {
            $number = ConvertTo-ProdPcUInt32 $value
            $bits = ConvertTo-ProdPcUInt32 $wanted
            if ($null -ne $number -and $null -ne $bits) { $wanted = [string]($number -bor $bits) }
        }
        $Actions.Add((New-ProdPcAction -Area 'nic' -Name $want.Keyword -Current $value -Wanted $wanted -Reason "dstack's NIC standard, $(Get-ProdPcField $entry 'chip') on the Dante leg (issue 255 / 346)" -Kind 'nic_advanced' -Target $Target))
    }
}

# The firewall (issue 255, dstack#155, the owner's ruling of 10.11.2026):
# dstack's two-network standard (dstack docs/two-networks.md section 3)
# replaces issue 233's "every profile off" on a PC with a Dante leg. Two
# states hold: every profile off, on a PC with no Dante leg only (issue 340:
# with a leg, Test-ProdPcDanteLeg, the group's rules filter nothing while the
# profiles are off, so it is the blocker firewall_off_with_dante_leg, the
# code of SongPlayer's own check), or dstack's
# standard: every profile on, its default actions Allow, every enabled Block
# rule in one of dstack's two groups: "dstack NDI off the Dante leg" (issue
# 409, dstack#609: none or exactly its two rules for Arena's mDNS) or
# "dstack Dante leg" (issue 322, dstack#264, dstack's
# tools/windows/dante-leg.ps1: the generic filter, the same on every PC),
# which holds by display name exactly its 12 rules (issues 401, 409), every
# one enabled Block, each bound to the Dante leg
# (InterfaceAlias Dante70) alone, none naming the app's exe (MediaPlayer.exe,
# or SongPlayer.exe before issue 361). The per-box group of dstack#155 is no
# longer accepted (issue 322: every PC moved): an enabled Block rule of it is
# a Block rule outside the groups. This script NEVER turns a profile off and
# never makes a group (dstack does): anything else is a blocker naming what
# differs. The same "attempted" rule as SongPlayer's own check
# (prod_env_firewall.rs): a profile on with no group rule and no default
# Allow is a firewall that is simply on (firewall_on), nothing more.
# The group is checked by NAME (and enabled Block, the adapter, no
# MediaPlayer.exe / SongPlayer.exe), never by its ports, addresses or
# programs: dstack's own dante-leg.ps1 -Mode check is the full verdict of
# the rule shapes. A rule
# of the group counts here whether enabled or not (a disabled one makes the
# group incomplete); SongPlayer's in-process check sees only enabled Block
# rules. A rule of the old group dstack155 is read only while it is an
# enabled Block rule (then it is one outside the group, once the standard is
# attempted: a default Allow or a rule of the group; with neither the
# firewall is simply on, firewall_on); a disabled leftover of it filters
# nothing, is not read and blocks nothing.
# (The group's name, its rules and the leg's alias are written as
# literals: the tests load only this file's functions.)

# dstack's rule group (issue 322; Rust's
# sp_core::prod_env::firewall::DANTE_LEG_GROUP, a test compares them).
function Get-ProdPcFirewallGroup {
    return 'dstack Dante leg'
}

# dstack's side groups (issue 409), each holding none or exactly its rules,
# by display name (Rust's SIDE_GROUPS, a test compares them).
# The NDI group (dstack#609): keeps Arena's NDI off the Dante leg.
function Get-ProdPcNdiGroup {
    return 'dstack NDI off the Dante leg'
}

function Get-ProdPcNdiRuleNames {
    return @('dstack NDI off the Dante leg: Arena mDNS out', 'dstack NDI off the Dante leg: Arena mDNS in')
}

# The mDNS hub's group (dstack#612, v0.6.308 -Mode mdns-hub): UDP 5353 on
# the Dante leg left to dmdns and DanteDiscovery alone.
function Get-ProdPcHubGroup {
    return 'dstack Dante leg mDNS hub'
}

function Get-ProdPcHubRuleNames {
    return @('dstack Dante leg mDNS hub: UDP out to 5353', 'dstack Dante leg mDNS hub: UDP out from 5353', 'dstack Dante leg mDNS hub: UDP in to 5353', 'dstack Dante leg mDNS hub: UDP in from 5353')
}

# Every side group: its name and its rules, in Rust's SIDE_GROUPS order.
function Get-ProdPcSideGroups {
    return @(
        [pscustomobject]@{ Name = (Get-ProdPcNdiGroup); Rules = @(Get-ProdPcNdiRuleNames) },
        [pscustomobject]@{ Name = (Get-ProdPcHubGroup); Rules = @(Get-ProdPcHubRuleNames) }
    )
}

# The generic group's rules by display name, as dstack v0.6.295+'s
# dante-leg.ps1 (Get-DanteLegRules, read at v1.9.1) creates them, in its
# order (issues 322, 401; Rust's
# sp_core::prod_env::firewall::DANTE_LEG_RULE_NAMES, a test compares them).
function Get-ProdPcDanteLegRuleNames {
    return @('dstack Dante leg: TCP in', 'dstack Dante leg: TCP out', 'dstack Dante leg: UDP in', 'dstack Dante leg: UDP in, ephemeral ports', 'dstack Dante leg: UDP out', 'dstack Dante leg: UDP out, from Dante''s ports', 'dstack Dante leg: svchost.exe UDP inbound', 'dstack Dante leg: svchost.exe UDP outbound', 'dstack Dante leg: mDNSResponder.exe UDP inbound', 'dstack Dante leg: mDNSResponder.exe UDP outbound', 'dstack Dante leg: mDNSResponder.exe (x86) UDP inbound', 'dstack Dante leg: mDNSResponder.exe (x86) UDP outbound')
}

# Issue 401: how the group's rule names differ from one of dstack's sets:
# the set's names no rule has (Missing) and the rules no name of the set is
# left for (Unexpected: a foreign name, or a second rule of one name).
# Padding and case ignored, as for the group's own name.
function Get-ProdPcRuleSetDifference {
    param([string[]]$Wanted, [string[]]$Names)
    $matched = @($Wanted | ForEach-Object { $false })
    $unexpected = @()
    foreach ($name in $Names) {
        $slot = -1
        for ($i = 0; $i -lt $Wanted.Count; $i++) {
            if (-not $matched[$i] -and $name.Trim() -eq $Wanted[$i]) { $slot = $i; break }
        }
        if ($slot -ge 0) { $matched[$slot] = $true } else { $unexpected += $name }
    }
    $missing = @(for ($i = 0; $i -lt $Wanted.Count; $i++) { if (-not $matched[$i]) { $Wanted[$i] } })
    return [pscustomobject]@{ Missing = $missing; Unexpected = $unexpected }
}

# Whether a rule of the facts' block_rules belongs to a group of dstack's
# (the Dante leg's unless named; by its group or its display group, padding
# and case ignored).
function Test-ProdPcRuleInGroup {
    param($Rule, [string]$Group = (Get-ProdPcFirewallGroup))
    foreach ($field in @('group', 'display_group')) {
        $value = [string](Get-ProdPcField $Rule $field)
        if ($value.Trim() -eq $Group) { return $true }
    }
    return $false
}

# A rule's name for a blocker: its display name, else its name.
function Get-ProdPcRuleName {
    param($Rule)
    $name = [string](Get-ProdPcField $Rule 'display_name')
    if ($name -eq '') { $name = [string](Get-ProdPcField $Rule 'name') }
    return $name
}

# A profile's two default actions, both Allow.
function Test-ProdPcFirewallAllows {
    param($Defaults, [string]$ProfileName)
    $profileDefaults = Get-ProdPcField $Defaults $ProfileName
    return ([string](Get-ProdPcField $profileDefaults 'inbound') -eq 'Allow' -and [string](Get-ProdPcField $profileDefaults 'outbound') -eq 'Allow')
}

function Add-ProdPcFirewallReview {
    param($Facts, $Blockers)
    $firewall = Get-ProdPcField $Facts 'firewall'
    $on = @()
    $off = @()
    $unread = $false
    foreach ($profileName in @('Domain', 'Private', 'Public')) {
        $enabled = Get-ProdPcField $firewall $profileName
        if ($enabled -is [bool]) {
            if ($enabled) { $on += $profileName } else { $off += $profileName }
        } else {
            $unread = $true
            $shown = if ($null -eq $enabled) { '(unread)' } else { "$enabled" }
            $Blockers.Add((New-ProdPcBlocker "unreadable:firewall:$($profileName.ToLower())" "the $profileName firewall profile reads $shown in the active store"))
        }
    }
    if ($unread) { return }
    if ($on.Count -eq 0) {
        if (Test-ProdPcDanteLeg $Facts) {
            $Blockers.Add((New-ProdPcBlocker 'firewall_off_with_dante_leg' "brana firewall je vypnuta a siet Dante (Dante70) nie je filtrovana - every profile is off on a PC with a Dante leg, so the rules of dstack's group filter nothing: switch the firewall on to dstack's standard (every profile on, default Allow in and out, the group dstack Dante leg); this script never switches the firewall"))
        }
        return
    }
    $standard = Get-ProdPcField $Facts 'firewall_standard'
    if ($null -eq $standard) {
        $Blockers.Add((New-ProdPcBlocker 'unreadable:firewall_rules' "a firewall profile is on and its rules were not read (no firewall_standard in the facts)"))
        return
    }
    $defaults = Get-ProdPcField $standard 'defaults'
    $groupRules = @(Get-ProdPcList $standard 'group_rules')
    $blockRules = @(Get-ProdPcList $standard 'block_rules')
    $allowing = @($on | Where-Object { Test-ProdPcFirewallAllows -Defaults $defaults -ProfileName $_ })
    if ($groupRules.Count -eq 0 -and $allowing.Count -eq 0) {
        foreach ($profileName in $on) {
            $Blockers.Add((New-ProdPcBlocker "firewall_on:$($profileName.ToLower())" "brana firewall je zapnuta ($profileName) a nie je nastavena podla standardu dstack (skupina pravidiel dstack Dante leg) - this script never turns a profile off: either every profile off (a PC with no Dante leg) or dstack's standard (dstack creates its group)"))
        }
        return
    }
    foreach ($profileName in @('Domain', 'Private', 'Public')) {
        if ($off -contains $profileName) {
            $Blockers.Add((New-ProdPcBlocker "firewall_off:$($profileName.ToLower())" "the $profileName firewall profile is off while dstack's standard is set up: it wants every profile on (this script never changes a profile)"))
        } elseif (-not (Test-ProdPcFirewallAllows -Defaults $defaults -ProfileName $profileName)) {
            $profileDefaults = Get-ProdPcField $defaults $profileName
            $Blockers.Add((New-ProdPcBlocker "firewall_default_block:$($profileName.ToLower())" "the $profileName firewall profile's default actions are inbound $(Get-ProdPcField $profileDefaults 'inbound'), outbound $(Get-ProdPcField $profileDefaults 'outbound'): dstack's standard wants Allow both ways"))
        }
    }
    $sideGroups = @(Get-ProdPcSideGroups)
    $foreign = @($blockRules | Where-Object { -not (Test-ProdPcRuleInGroup $_) })
    $outside = @($foreign | Where-Object {
            $rule = $_
            @($sideGroups | Where-Object { Test-ProdPcRuleInGroup $rule $_.Name }).Count -eq 0
        } | ForEach-Object { Get-ProdPcRuleName $_ })
    if ($outside.Count -gt 0) {
        $Blockers.Add((New-ProdPcBlocker 'firewall_block_outside_group' "enabled Block rules outside dstack's group (dstack Dante leg): $($outside -join ', ')"))
    }
    # Issue 409: each of dstack's side groups holds none or exactly its rules.
    foreach ($side in $sideGroups) {
        $names = @($foreign | Where-Object { Test-ProdPcRuleInGroup $_ $side.Name } | ForEach-Object { Get-ProdPcRuleName $_ })
        if ($names.Count -eq 0) { continue }
        $difference = Get-ProdPcRuleSetDifference -Wanted $side.Rules -Names $names
        $detail = ''
        if ($difference.Missing.Count -gt 0) { $detail += "; missing: $($difference.Missing -join ', ')" }
        if ($difference.Unexpected.Count -gt 0) { $detail += "; not dstack's: $($difference.Unexpected -join ', ')" }
        if ($detail -ne '') {
            $Blockers.Add((New-ProdPcBlocker 'firewall_side_group_incomplete' "the group $($side.Name) holds $($names.Count) enabled Block rule(s): dstack wants none or exactly its $($side.Rules.Count)$detail"))
        }
    }
    # Issue 322: each group rule carries its group (the read names it; facts
    # saved by an older -SaveFacts have none, or the old group's: read the
    # box again).
    $newRules = @($groupRules | Where-Object { [string](Get-ProdPcField $_ 'group') -eq (Get-ProdPcFirewallGroup) })
    $unknown = @($groupRules | Where-Object { [string](Get-ProdPcField $_ 'group') -ne (Get-ProdPcFirewallGroup) } | ForEach-Object { [string](Get-ProdPcField $_ 'name') })
    if ($unknown.Count -gt 0) {
        $Blockers.Add((New-ProdPcBlocker 'unreadable:firewall_rules' "group rules read with no group of dstack's: $($unknown -join ', ')"))
    }
    $blocks = @($newRules | Where-Object { $true -eq (Get-ProdPcField $_ 'enabled') -and [string](Get-ProdPcField $_ 'action') -eq 'Block' })
    $names = @($newRules | ForEach-Object { [string](Get-ProdPcField $_ 'display_name') })
    # Issue 401: judged by the rules' names.
    $wanted = @(Get-ProdPcDanteLegRuleNames)
    $difference = Get-ProdPcRuleSetDifference -Wanted $wanted -Names $names
    $missing = @($difference.Missing)
    $unexpected = @($difference.Unexpected)
    if ($blocks.Count -ne $newRules.Count -or $missing.Count -gt 0 -or $unexpected.Count -gt 0) {
        $detail = ''
        if ($missing.Count -gt 0) { $detail += "; missing: $($missing -join ', ')" }
        if ($unexpected.Count -gt 0) { $detail += "; not dstack's: $($unexpected -join ', ')" }
        $Blockers.Add((New-ProdPcBlocker 'firewall_group_incomplete' "the group dstack Dante leg holds $($newRules.Count) rule(s), $($blocks.Count) of them enabled Block: dstack's generic filter (dante-leg.ps1) wants exactly its $($wanted.Count), all enabled Block$detail"))
    }
    $unbound = @($groupRules | Where-Object {
            $aliases = @(Get-ProdPcList $_ 'interface_alias')
            -not ($aliases.Count -eq 1 -and [string]$aliases[0] -eq 'Dante70')
        } | ForEach-Object {
            $aliases = @(Get-ProdPcList $_ 'interface_alias')
            $bound = if ($aliases.Count -eq 0) { 'no interface' } else { $aliases -join ' + ' }
            "$([string](Get-ProdPcField $_ 'name')) on $bound"
        })
    if ($unbound.Count -gt 0) {
        $Blockers.Add((New-ProdPcBlocker 'firewall_group_interface' "rules of dstack's group not bound to the Dante leg (Dante70) alone: $($unbound -join ', ')"))
    }
    $songplayer = @($groupRules | Where-Object {
            # Issue 361: the app's exe is MediaPlayer.exe; SongPlayer.exe is
            # its name before (case ignored, -contains).
            @(Get-ProdPcList $_ 'programs' | Where-Object { @('MediaPlayer.exe', 'SongPlayer.exe') -contains ([string]$_ -split '[\\/]')[-1] }).Count -gt 0
        } | ForEach-Object { [string](Get-ProdPcField $_ 'name') })
    if ($songplayer.Count -gt 0) {
        $Blockers.Add((New-ProdPcBlocker 'firewall_group_songplayer' "rules of dstack's group name the app's exe, MediaPlayer.exe or SongPlayer.exe (it holds the native Dante device): $($songplayer -join ', ')"))
    }
}

# Windows PowerShell 5.1's System.Array type data makes ConvertTo-Json write
# a wrapped array as {"value": [...], "Count": n}: drop it (the documented
# workaround; PowerShell 6+ has none).
function Remove-ProdPcArrayTypeData {
    if ($PSVersionTable.PSVersion.Major -lt 6) {
        Remove-TypeData -TypeName System.Array -ErrorAction SilentlyContinue
    }
}

# NDI's settings file parsed. PowerShell 5.1's own error repeats the whole
# input, and this file holds remote connections: the error here never does.
function ConvertFrom-ProdPcNdiJson {
    param([string]$Text)
    try { return ($Text | ConvertFrom-Json) } catch { $length = $Text.Length }
    throw "NDI's settings file is not valid JSON ($length characters)"
}

# Whether NDI senders may use reliable UDP by NDI's settings file: its
# value as the plan shows it ('(none)' = NDI's own default, which is on).
function Get-ProdPcNdiRudpSend {
    param([string]$Text)
    if ($Text.Trim() -eq '') { return '(none)' }
    $node = ConvertFrom-ProdPcNdiJson -Text $Text
    foreach ($name in @('ndi', 'rudp', 'send', 'enable')) {
        $node = Get-ProdPcField $node $name
        if ($null -eq $node) { return '(none)' }
    }
    return $node
}

# NDI's settings file with reliable UDP off for senders, all else kept.
function ConvertTo-ProdPcNdiRudpOff {
    param([string]$Text)
    Remove-ProdPcArrayTypeData
    $config = if ($Text.Trim() -eq '') { [pscustomobject]@{} } else { ConvertFrom-ProdPcNdiJson -Text $Text }
    $node = $config
    foreach ($name in @('ndi', 'rudp', 'send')) {
        $next = Get-ProdPcField $node $name
        if ($null -eq $next) {
            $next = [pscustomobject]@{}
            $node | Add-Member -NotePropertyName $name -NotePropertyValue $next -Force
        }
        $node = $next
    }
    $node | Add-Member -NotePropertyName 'enable' -NotePropertyValue $false -Force
    return (ConvertTo-Json -InputObject $config -Depth 50)
}

# A facts file from before issue 416 has no 'ndi': nothing is planned (a
# live read always has it, Read-ProdPcFacts).
function Add-ProdPcNdiReview {
    param($Facts, $Actions, $Blockers)
    $ndi = Get-ProdPcField $Facts 'ndi'
    if ($null -eq $ndi) { return }
    $unreadable = Get-ProdPcField $ndi 'unreadable'
    if ($null -ne $unreadable) {
        $Blockers.Add((New-ProdPcBlocker 'unreadable:ndi' "reliable UDP for NDI senders was not checked: $unreadable"))
        return
    }
    $current = Get-ProdPcField $ndi 'rudp_send'
    if ($current -is [bool] -and -not $current) { return }
    $Actions.Add((New-ProdPcAction -Area 'ndi' -Name 'rudp.send.enable' -Current $current -Wanted $false -Reason 'NDI over reliable UDP stops for 0.4 s when packets overtake each other (issue 416)' -Kind 'ndi_config' -Target @{ Path = (Get-ProdPcField $ndi 'path') }))
}

# The notebook's audio DSP, disabled (issue 432; facts without it: nothing).
function Add-ProdPcAudioDspReview {
    param($Facts, $Actions)
    foreach ($device in @(Get-ProdPcList $Facts 'audio_dsp')) {
        if ($true -ne (Get-ProdPcField $device 'enabled')) { continue }
        $Actions.Add((New-ProdPcAction -Area 'audio' -Name "$(Get-ProdPcField $device 'name') enabled" -Current $true -Wanted $false -Reason "its driver holds CPU 0 for 7 ms when it wakes and Dante loses blocks (issue 432)" -Kind 'pnp_disable' -Target @{ InstanceId = [string](Get-ProdPcField $device 'instance_id') }))
    }
}

# Every action the profile needs on this PC (only what differs, in the
# order of the header) and every blocker.
function Get-ProdPcReview {
    param($Facts)
    $actions = New-Object System.Collections.Generic.List[object]
    $blockers = New-Object System.Collections.Generic.List[object]
    $wants = @(Get-ProdPcRegistryWants)
    $addRegistry = {
        param($area)
        foreach ($want in $wants) {
            if ($want.Area -ne $area) { continue }
            $fact = Find-ProdPcRegistryFact -Facts $Facts -Path $want.Path -Name $want.Name
            if (Test-ProdPcRegistryHolds -Want $want -Fact $fact) { continue }
            $actions.Add((New-ProdPcAction -Area $want.Area -Name $want.Name -Current (Format-ProdPcRegistryFact -Want $want -Fact $fact) -Wanted $want.Wanted -Reason $want.Reason -Kind 'registry' -Target @{ Path = $want.Path; Type = $want.Type }))
        }
    }
    & $addRegistry 'windows_update'
    & $addRegistry 'windows_store'
    & $addRegistry 'mmcss'
    Add-ProdPcSoundGridReview -Facts $Facts -Actions $actions -Blockers $blockers

    $power = Get-ProdPcField $Facts 'power'
    $cores = ConvertTo-ProdPcUInt32 (Get-ProdPcField $power 'cpmincores_ac')
    if ($null -eq $cores -or $cores -ne 100) {
        $current = if ($null -eq $cores) { '(none)' } else { $cores }
        $actions.Add((New-ProdPcAction -Area 'power' -Name 'CPMINCORES' -Current $current -Wanted ([uint32]100) -Reason "no core parking on the active scheme (Waves' guide)" -Kind 'power'))
    }

    $defender = Get-ProdPcField $Facts 'defender'
    $service = [string](Get-ProdPcField $defender 'service')
    $before = $actions.Count
    if ($service -eq 'Running') {
        $preferences = Get-ProdPcField $defender 'preferences'
        foreach ($want in @(Get-ProdPcDefenderWants)) {
            $value = Get-ProdPcField $preferences $want.Name
            if ($want.Wanted -is [bool]) {
                $holds = ($value -is [bool] -and $value -eq $want.Wanted)
            } else {
                $number = ConvertTo-ProdPcUInt32 $value
                $holds = ($null -ne $number -and $number -eq $want.Wanted)
            }
            if ($holds) { continue }
            $current = if ($null -eq $value) { '(none)' } else { $value }
            $actions.Add((New-ProdPcAction -Area 'defender' -Name $want.Name -Current $current -Wanted $want.Wanted -Reason $want.Reason -Kind 'defender'))
        }
    } elseif ($service -ne 'Stopped' -and $service -ne 'missing') {
        $blockers.Add((New-ProdPcBlocker 'unreadable:defender' "the WinDefend service is '$service': its preferences cannot be read now; run this again"))
    }
    & $addRegistry 'defender_policy'
    $defenderPending = $actions.Count -gt $before
    if ($service -eq 'Running' -and $true -eq (Get-ProdPcField $defender 'realtime_enabled') -and -not $defenderPending) {
        $text = 'ochrana Windows Defender v realnom case je stale zapnuta, hoci jej nastavenia su vypnute'
        if ($true -eq (Get-ProdPcField $defender 'tamper_protected')) {
            $text = "$text - Tamper Protection is on: turn it off in Windows Security (Virus & threat protection > Manage settings > Tamper Protection), then run this again"
        }
        $blockers.Add((New-ProdPcBlocker 'defender_realtime_on' $text))
    }

    Add-ProdPcFirewallReview -Facts $Facts -Blockers $blockers
    Add-ProdPcEveryNicReview -Facts $Facts -Actions $actions -Blockers $blockers
    Add-ProdPcNdiReview -Facts $Facts -Actions $actions -Blockers $blockers
    Add-ProdPcAudioDspReview -Facts $Facts -Actions $actions
    return [pscustomobject]@{ Actions = $actions.ToArray(); Blockers = $blockers.ToArray() }
}

# The plan: facts -> the ordered actions {Area, Name, Current, Wanted,
# Reason} (plus how to apply each), ONLY what differs. Emitted one by one:
# collect with @(Get-ProdPcPlan $facts).
function Get-ProdPcPlan {
    param($Facts)
    return (Get-ProdPcReview -Facts $Facts).Actions
}

# What the script cannot do for the operator (emitted one by one).
function Get-ProdPcBlockers {
    param($Facts)
    return (Get-ProdPcReview -Facts $Facts).Blockers
}

# The key that identifies an action across two reads.
function Get-ProdPcActionKey {
    param($Action)
    return "$($Action.Area)|$($Action.AdapterGuid)|$($Action.Name)"
}

# One action as the log shows it.
function Format-ProdPcAction {
    param($Action)
    $on = if ($Action.Adapter) { "adapter '$($Action.Adapter)' " } else { '' }
    return "$($Action.Area) $on$($Action.Name): $($Action.Current) -> $($Action.Wanted)"
}

# ---------------------------------------------------------------------------
# Windows glue: the read and the apply (run on the boxes; the read also on
# the Windows CI job, plan only)
# ---------------------------------------------------------------------------

# A native command's exit code and output (stderr included) as text. Native
# stderr must never become a terminating error here: ErrorActionPreference
# is Continue around the call.
function Invoke-ProdPcNative {
    param([string]$File, [string[]]$Arguments)
    $previous = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    try {
        $lines = @(& $File @Arguments 2>&1 | ForEach-Object { "$_" })
        $code = $LASTEXITCODE
    } finally {
        $ErrorActionPreference = $previous
    }
    return [pscustomobject]@{ Code = $code; Text = ($lines -join "`n") }
}

function Test-ProdPcWindows {
    return ([System.Environment]::OSVersion.Platform -eq [System.PlatformID]::Win32NT)
}

function Test-ProdPcElevated {
    $identity = [Security.Principal.WindowsIdentity]::GetCurrent()
    $principal = New-Object Security.Principal.WindowsPrincipal($identity)
    return $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
}

# One registry value as a fact: {path, name, kind, value}; kind and value
# null when the key or the value does not exist. A DWORD is kept unsigned.
function Read-ProdPcRegistryValue {
    param([string]$Path, [string]$Name)
    $entry = [ordered]@{ path = $Path; name = $Name; kind = $null; value = $null }
    if (-not (Test-Path -LiteralPath $Path)) { return [pscustomobject]$entry }
    $key = Get-Item -LiteralPath $Path
    if (@($key.GetValueNames()) -notcontains $Name) { return [pscustomobject]$entry }
    $kind = [string]$key.GetValueKind($Name)
    $raw = $key.GetValue($Name, $null, [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
    $entry.kind = $kind
    if ($kind -eq 'DWord') {
        $entry.value = ConvertTo-ProdPcUInt32 $raw
    } elseif ($kind -eq 'MultiString') {
        $entry.value = (@($raw) -join ' ')
    } else {
        $entry.value = "$raw"
    }
    return [pscustomobject]$entry
}

# A network adapter instance's settings (only the keywords the profile
# reads: the SoundGrid ones and every one dstack's NIC standard names, each
# as text: a DWORD in decimal, a multi-string joined).
function Read-ProdPcNicSettings {
    param([string]$KeyPath, [string[]]$StandardKeywords)
    $key = Get-Item -LiteralPath $KeyPath
    $names = @($key.GetValueNames())
    $keywords = New-Object System.Collections.Generic.List[string]
    foreach ($group in @(Get-ProdPcNicGroups)) { foreach ($keyword in $group.Keywords) { $keywords.Add($keyword) } }
    foreach ($keyword in @($StandardKeywords) + @('PnPCapabilities')) {
        if (-not $keywords.Contains($keyword)) { $keywords.Add($keyword) }
    }
    $settings = [ordered]@{}
    foreach ($keyword in $keywords) {
        if ($names -notcontains $keyword) { continue }
        $kind = [string]$key.GetValueKind($keyword)
        $raw = $key.GetValue($keyword, $null, [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
        if ($kind -eq 'DWord') {
            $settings[$keyword] = [string](ConvertTo-ProdPcUInt32 $raw)
        } elseif ($kind -eq 'MultiString') {
            $settings[$keyword] = (@($raw) -join ' ')
        } else {
            $settings[$keyword] = ("$raw").Trim()
        }
    }
    return [pscustomobject]$settings
}

# Every physical adapter: names, addresses, its instance key in the network
# class (found by NetCfgInstanceId; only the 4-digit keys are opened: the
# class key also holds a 'Properties' key an administrator cannot read) and
# its settings (the SoundGrid keywords and $StandardKeywords), its first
# hardware id (dstack's NIC standard matches an entry by it).
function Read-ProdPcAdapters {
    param([string[]]$StandardKeywords = @())
    $classPath = 'HKLM:\SYSTEM\CurrentControlSet\Control\Class\{4d36e972-e325-11ce-bfc1-08002be10318}'
    $class = Get-Item -LiteralPath $classPath
    $instances = @{}
    foreach ($subName in @($class.GetSubKeyNames())) {
        if ($subName -notmatch '^[0-9]{4}$') { continue }
        $sub = $class.OpenSubKey($subName)
        if ($null -eq $sub) { continue }
        try {
            $id = $sub.GetValue('NetCfgInstanceId')
            if ($null -ne $id -and "$id" -ne '') { $instances[("$id").ToUpperInvariant()] = "$classPath\$subName" }
        } finally {
            $sub.Close()
        }
    }
    foreach ($adapter in @(Get-NetAdapter -Physical)) {
        $guid = [string]$adapter.InterfaceGuid
        $keyPath = $instances[$guid.ToUpperInvariant()]
        $settings = $null
        $driverKeywords = $null
        $provider = $null
        if ($null -ne $keyPath) {
            $settings = Read-ProdPcNicSettings -KeyPath $keyPath -StandardKeywords $StandardKeywords
            $driverKeywords = Read-ProdPcDriverKeywords -KeyPath $keyPath
            $provider = [string]((Get-Item -LiteralPath $keyPath).GetValue('ProviderName', ''))
        }
        $hardwareId = $null
        try {
            $ids = @((Get-PnpDeviceProperty -InstanceId $adapter.PnPDeviceID -KeyName 'DEVPKEY_Device_HardwareIds' -ErrorAction Stop).Data)
            if ($ids.Count -gt 0 -and "$($ids[0])" -ne '') { $hardwareId = [string]$ids[0] }
        } catch {
            # No hardware id read: the PnP device id stands in (Get-ProdPcHardwareId).
            Write-Host "setup-prod-pc: no hardware id read for '$($adapter.Name)' ($($_.Exception.Message)): its PnP device id stands in"
            $hardwareId = $null
        }
        [pscustomobject][ordered]@{
            name = [string]$adapter.Name
            guid = $guid
            description = [string]$adapter.InterfaceDescription
            media = [string]$adapter.PhysicalMediaType
            status = [string]$adapter.Status
            mac = [string]$adapter.MacAddress
            permanent_mac = [string]$adapter.PermanentAddress
            pnp_device_id = [string]$adapter.PnPDeviceID
            hardware_id = $hardwareId
            provider_name = $provider
            class_key = $keyPath
            settings = $settings
            driver_keywords = $driverKeywords
        }
    }
}

# The keywords an adapter's driver offers: its class key's Ndi\Params
# subkeys (what Get-NetAdapterAdvancedProperty lists), $null with no such key.
function Read-ProdPcDriverKeywords {
    param([string]$KeyPath)
    $params = Join-Path $KeyPath 'Ndi\Params'
    if (-not (Test-Path -LiteralPath $params)) { return $null }
    return , @((Get-Item -LiteralPath $params).GetSubKeyNames())
}

# Whether the Dante leg's adapter Dante70 is there (Test-ProdPcDanteLeg): a
# leftover one (Not Present, a removed VLAN) or one turned off is no leg.
# dstack's standard names the leg Dante70 (its firewall group is bound to it);
# a Dante output on an adapter named otherwise gets no RTL8156 values from
# this script, while SongPlayer's gate (the output's address) still names them.
function Read-ProdPcDanteLeg {
    $legs = @(Get-NetAdapter -IncludeHidden | Where-Object {
            [string]$_.Name -eq 'Dante70' -and [string]$_.Status -notin @('Not Present', 'Disabled')
        })
    return ($legs.Count -gt 0)
}

# A user's roaming AppData by SID: the user's own shell folder when the
# user's hive is loaded (the SongPlayer task logs on interactively), else
# the profile's AppData\Roaming.
function Get-ProdPcUserAppData {
    param([string]$Sid)
    $profileKey = "HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\ProfileList\$Sid"
    if (-not (Test-Path -LiteralPath $profileKey)) { throw "the user $Sid has no profile on this PC" }
    $profileDir = [string](Get-Item -LiteralPath $profileKey).GetValue('ProfileImagePath')
    if ($profileDir -eq '') { throw "the user $Sid's profile has no ProfileImagePath" }
    $shellFolders = "Registry::HKEY_USERS\$Sid\Software\Microsoft\Windows\CurrentVersion\Explorer\User Shell Folders"
    if (Test-Path -LiteralPath $shellFolders) {
        $raw = (Get-Item -LiteralPath $shellFolders).GetValue('AppData', $null, [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
        if ($null -ne $raw -and "$raw" -ne '') {
            $path = "$raw" -ireplace '%USERPROFILE%', $profileDir.Replace('$', '$$')
            return [Environment]::ExpandEnvironmentVariables($path)
        }
    }
    return (Join-Path $profileDir 'AppData\Roaming')
}

# Where the SoundGrid driver hosted by SongPlayer reads its preferences:
# the %APPDATA% of the user the app's scheduled task runs as (the deploy's
# runner may be another user); with no task yet (a new PC), the user
# running this script. Issue 361: the task is MediaPlayer; a box the deploy
# has not cut over yet (this script runs before the task moves) still has
# SongPlayer's.
function Resolve-SoundGridPreferencesPath {
    $relative = 'Waves Audio\Preferences\SoundGrid.Driver.preferences'
    $me = [System.Security.Principal.WindowsIdentity]::GetCurrent()
    $taskName = 'MediaPlayer'
    $tasks = @(Get-ScheduledTask -TaskName $taskName -ErrorAction SilentlyContinue)
    if ($tasks.Count -eq 0) {
        $taskName = 'SongPlayer'
        $tasks = @(Get-ScheduledTask -TaskName $taskName -ErrorAction SilentlyContinue)
    }
    if ($tasks.Count -gt 1) { throw "$($tasks.Count) scheduled tasks are named ${taskName}: which user the app runs as is unclear" }
    if ($tasks.Count -eq 0) {
        return [pscustomobject]@{
            User = "$($me.Name) (no MediaPlayer or SongPlayer task yet: the user running this script)"
            Path = (Join-Path ([Environment]::GetFolderPath('ApplicationData')) $relative)
        }
    }
    $userId = [string]$tasks[0].Principal.UserId
    if ($userId -eq '') { throw "the $taskName task names no user" }
    if ($userId -match '^S-1-') {
        $sid = $userId
    } else {
        $sid = (New-Object System.Security.Principal.NTAccount($userId)).Translate([System.Security.Principal.SecurityIdentifier]).Value
    }
    if ($sid -eq $me.User.Value) {
        $appData = [Environment]::GetFolderPath('ApplicationData')
    } else {
        $appData = Get-ProdPcUserAppData -Sid $sid
    }
    return [pscustomobject]@{ User = "$userId (the $taskName task's user)"; Path = (Join-Path $appData $relative) }
}

function Read-ProdPcSoundGrid {
    $installed = Test-Path -LiteralPath 'HKLM:\SYSTEM\CurrentControlSet\Services\SoundGridProtocol'
    $soundgrid = [ordered]@{
        installed = $installed; preferences_user = $null; preferences_path = $null
        preferences = $null; preferences_error = $null; adapters = @()
    }
    if (-not $installed) { return $soundgrid }
    try {
        $where = Resolve-SoundGridPreferencesPath
        $soundgrid.preferences_user = $where.User
        $soundgrid.preferences_path = $where.Path
        if (Test-Path -LiteralPath $where.Path -PathType Leaf) {
            $soundgrid.preferences = [System.IO.File]::ReadAllText($where.Path)
        }
    } catch {
        $soundgrid.preferences_error = $_.Exception.Message
    }
    $soundgrid.adapters = @(Read-ProdPcAdapters)
    return $soundgrid
}

function Read-ProdPcPower {
    $active = Invoke-ProdPcNative -File 'powercfg.exe' -Arguments @('/getactivescheme')
    $scheme = [regex]::Match($active.Text, '([0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12})')
    if ($active.Code -ne 0 -or -not $scheme.Success) { throw "powercfg /getactivescheme names no scheme: $($active.Text)" }
    $name = [regex]::Match($active.Text, '\(([^)]*)\)\s*$')
    $query = Invoke-ProdPcNative -File 'powercfg.exe' -Arguments @('/qh', 'SCHEME_CURRENT', 'SUB_PROCESSOR', 'CPMINCORES')
    $cores = $null
    if ($query.Code -eq 0) {
        $cores = Get-PowercfgAcIndex $query.Text
        if ($null -eq $cores) { throw "powercfg /qh gave no CPMINCORES AC index: $($query.Text)" }
    }
    return [ordered]@{
        scheme_guid = $scheme.Groups[1].Value.ToLowerInvariant()
        scheme_name = $(if ($name.Success) { $name.Groups[1].Value } else { $null })
        cpmincores_ac = $cores
    }
}

function Read-ProdPcDefender {
    $defender = [ordered]@{ service = 'missing'; realtime_enabled = $null; tamper_protected = $null; preferences = $null }
    $service = Get-Service -Name 'WinDefend' -ErrorAction SilentlyContinue
    if ($null -eq $service) { return $defender }
    $defender.service = [string]$service.Status
    if ($defender.service -ne 'Running') { return $defender }
    $status = Get-MpComputerStatus
    $defender.realtime_enabled = [bool]$status.RealTimeProtectionEnabled
    $tamper = $status.PSObject.Properties['IsTamperProtected']
    if ($null -ne $tamper) { $defender.tamper_protected = [bool]$tamper.Value }
    $mp = Get-MpPreference
    $preferences = [ordered]@{}
    foreach ($want in @(Get-ProdPcDefenderWants)) {
        $value = $mp.($want.Name)
        if ($want.Wanted -is [bool]) { $preferences[$want.Name] = [bool]$value } else { $preferences[$want.Name] = [int]$value }
    }
    $defender.preferences = $preferences
    return $defender
}

# The firewall's ACTIVE store (the local settings merged with every group
# policy): what lane 1 gates.
function Read-ProdPcFirewall {
    $firewall = [ordered]@{}
    foreach ($fwProfile in @(Get-NetFirewallProfile -PolicyStore ActiveStore)) {
        $enabled = [string]$fwProfile.Enabled
        if ($enabled -eq 'True') { $firewall[[string]$fwProfile.Name] = $true }
        elseif ($enabled -eq 'False') { $firewall[[string]$fwProfile.Name] = $false }
        else { $firewall[[string]$fwProfile.Name] = $enabled }
    }
    return $firewall
}

# Get-NetFirewallRule's own "nothing matches" (an ObjectNotFound error) is
# no failure; any other error is.
function Get-ProdPcFirewallRules {
    param([hashtable]$Filter)
    $found = @(Get-NetFirewallRule @Filter -PolicyStore ActiveStore -ErrorAction SilentlyContinue -ErrorVariable ruleErrors)
    foreach ($ruleError in @($ruleErrors)) {
        if ([string]$ruleError.CategoryInfo.Category -ne 'ObjectNotFound') { throw $ruleError }
    }
    return $found
}

# Issue 255 (dstack#155): the facts dstack's standard is judged by, from the
# ACTIVE store: each profile's default actions, every enabled Block rule
# (name and group), and every rule of dstack's group (issue 322: "dstack
# Dante leg", each rule with its group) with its interface and program
# filters. Read only: creating a group is dstack's job.
function Read-ProdPcFirewallStandard {
    $defaults = [ordered]@{}
    foreach ($fwProfile in @(Get-NetFirewallProfile -PolicyStore ActiveStore)) {
        $defaults[[string]$fwProfile.Name] = [ordered]@{
            inbound = [string]$fwProfile.DefaultInboundAction
            outbound = [string]$fwProfile.DefaultOutboundAction
        }
    }
    $blockRules = New-Object System.Collections.Generic.List[object]
    foreach ($rule in @(Get-ProdPcFirewallRules @{ Enabled = 'True'; Action = 'Block' })) {
        $blockRules.Add([ordered]@{
                name = [string]$rule.Name
                display_name = [string]$rule.DisplayName
                group = [string]$rule.Group
                display_group = [string]$rule.DisplayGroup
            })
    }
    $groupRules = New-Object System.Collections.Generic.List[object]
    $group = Get-ProdPcFirewallGroup
    foreach ($rule in @(Get-ProdPcFirewallRules @{ Group = $group })) {
        $interfaces = @(@($rule | Get-NetFirewallInterfaceFilter) | ForEach-Object { @($_.InterfaceAlias) } | ForEach-Object { [string]$_ })
        $programs = @(@($rule | Get-NetFirewallApplicationFilter) | ForEach-Object { [string]$_.Program })
        $groupRules.Add([ordered]@{
                name = [string]$rule.Name
                display_name = [string]$rule.DisplayName
                group = $group
                enabled = ([string]$rule.Enabled -eq 'True')
                action = [string]$rule.Action
                interface_alias = $interfaces
                programs = $programs
            })
    }
    return [ordered]@{ defaults = $defaults; block_rules = $blockRules.ToArray(); group_rules = $groupRules.ToArray() }
}

# dstack's NIC standard from a path or a URL (default: the pinned tag's copy
# on GitHub, Get-ProdPcNicStandardUrl). Not read = an error: the plan never
# runs without it.
function Read-ProdPcNicStandard {
    param([string]$Source)
    if ($Source -match '^https?://') {
        # Windows PowerShell 5.1 may not offer TLS 1.2 by default.
        [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
        $client = New-Object System.Net.WebClient
        try {
            $bytes = $client.DownloadData($Source)
        } finally {
            $client.Dispose()
        }
        Assert-ProdPcNicStandardBytes -Bytes $bytes -Source $Source
        $text = [System.Text.Encoding]::UTF8.GetString($bytes)
    } else {
        $text = Get-Content -Raw -LiteralPath $Source
    }
    return (ConvertFrom-ProdPcNicStandard -Text ([string]$text))
}

# The fetched standard's bytes must be the pinned file (Get-ProdPcNicStandardSha256).
function Assert-ProdPcNicStandardBytes {
    param([byte[]]$Bytes, [string]$Source)
    $sha = [System.Security.Cryptography.SHA256]::Create()
    try {
        $hash = -join ($sha.ComputeHash($Bytes) | ForEach-Object { $_.ToString('x2') })
    } finally {
        $sha.Dispose()
    }
    if ($hash -ne (Get-ProdPcNicStandardSha256)) {
        throw "dstack's NIC standard from $Source has the sha256 $hash, not the pinned $(Get-ProdPcNicStandardSha256) (the tag $(Get-ProdPcDstackTag) moved?)"
    }
}

# The facts with dstack's NIC standard the plan judges by (nic_standard).
function Add-ProdPcFactsStandard {
    param($Facts, $Standard)
    $Facts | Add-Member -NotePropertyName nic_standard -NotePropertyValue $Standard -Force
    return $Facts
}

# NDI's settings file, reduced to the one value the plan needs: the rest
# (remote connections among it) must not reach a log or a facts file. A file
# that cannot be read or parsed blocks NDI alone: the rest still applies.
function Read-ProdPcNdi {
    $path = Join-Path $env:ProgramData 'NDI\ndi-config.v1.json'
    try {
        $text = if (Test-Path -LiteralPath $path) { [IO.File]::ReadAllText($path) } else { '' }
        return [ordered]@{ path = $path; rudp_send = (Get-ProdPcNdiRudpSend -Text $text) }
    } catch {
        return [ordered]@{ path = $path; unreadable = $_.Exception.Message }
    }
}

# Intel's audio DSP by its bus driver's service; problem 22 = disabled.
function Read-ProdPcAudioDsp {
    foreach ($device in @(Get-PnpDevice | Where-Object { $_.Service -eq 'IntcAudioBus' })) {
        [ordered]@{ name = [string]$device.FriendlyName; instance_id = [string]$device.InstanceId; enabled = ([int]$device.Problem -ne 22) }
    }
}

# Written beside the file and swapped in, so NDI never reads half of it;
# the file as it was before the first change stays as *.before-setup.json.
function Set-ProdPcNdiRudpOff {
    param([string]$Path)
    $text = if (Test-Path -LiteralPath $Path) { [IO.File]::ReadAllText($Path) } else { '' }
    $new = "$Path.new"
    New-Item -ItemType Directory -Force -Path (Split-Path -Parent $Path) | Out-Null
    [IO.File]::WriteAllText($new, (ConvertTo-ProdPcNdiRudpOff -Text $text), (New-Object System.Text.UTF8Encoding $false))
    if ($text -eq '') {
        Move-Item -LiteralPath $new -Destination $Path -Force
    } else {
        $backup = [IO.Path]::ChangeExtension($Path, 'before-setup.json')
        if (Test-Path -LiteralPath $backup) { $backup = [NullString]::Value }
        [IO.File]::Replace($new, $Path, $backup)
    }
}

# Every fact the plan needs, read from this PC, in the same shape as a
# -FactsJson file (a JSON round trip: the plan always reads that shape).
# Each adapter's settings: every keyword dstack's NIC standard names.
function Read-ProdPcFacts {
    param($Standard)
    Remove-ProdPcArrayTypeData
    $registry = New-Object System.Collections.Generic.List[object]
    foreach ($want in @(Get-ProdPcRegistryWants)) {
        $registry.Add((Read-ProdPcRegistryValue -Path $want.Path -Name $want.Name))
    }
    $facts = [ordered]@{
        registry = $registry.ToArray()
        soundgrid = Read-ProdPcSoundGrid
        adapters = @(Read-ProdPcAdapters -StandardKeywords @(Get-ProdPcStandardKeywords $Standard))
        dante_leg = Read-ProdPcDanteLeg
        power = Read-ProdPcPower
        defender = Read-ProdPcDefender
        firewall = Read-ProdPcFirewall
        firewall_standard = Read-ProdPcFirewallStandard
        ndi = Read-ProdPcNdi
        audio_dsp = @(Read-ProdPcAudioDsp)
    }
    $back = ConvertTo-Json -InputObject $facts -Depth 20 | ConvertFrom-Json
    # The plan reads only this shape: a list that did not come back as a
    # list would read as nothing set (or no adapter), never as an error.
    $registryBack = @(Get-ProdPcList $back 'registry')
    $adaptersRead = @($facts.soundgrid.adapters).Count
    $adaptersBack = @(Get-ProdPcList (Get-ProdPcField $back 'soundgrid') 'adapters')
    $everyNicBack = @(Get-ProdPcList $back 'adapters')
    if ($everyNicBack.Count -ne @($facts.adapters).Count) {
        throw "the facts did not come back from their JSON round trip in shape ($($everyNicBack.Count) of $(@($facts.adapters).Count) wired and other adapters)"
    }
    $groupRulesBack = @(Get-ProdPcList (Get-ProdPcField $back 'firewall_standard') 'group_rules')
    if ($groupRulesBack.Count -ne @($facts.firewall_standard.group_rules).Count) {
        throw "the facts did not come back from their JSON round trip in shape ($($groupRulesBack.Count) of $(@($facts.firewall_standard.group_rules).Count) firewall group rules)"
    }
    if ($registryBack.Count -ne $registry.Count -or $null -eq (Get-ProdPcField $registryBack[0] 'path') -or $adaptersBack.Count -ne $adaptersRead) {
        throw "the facts did not come back from their JSON round trip in shape ($($registryBack.Count) of $($registry.Count) registry values, $($adaptersBack.Count) of $adaptersRead adapters)"
    }
    return $back
}

function Set-ProdPcRegistryValue {
    param([string]$Path, [string]$Name, [string]$Type, $Value)
    if (-not (Test-Path -LiteralPath $Path)) { New-Item -Path $Path -Force | Out-Null }
    if ($Type -eq 'DWord') { $data = ConvertTo-ProdPcInt32 $Value } else { $data = [string]$Value }
    New-ItemProperty -LiteralPath $Path -Name $Name -PropertyType $Type -Value $data -Force | Out-Null
}

# Apply one action (an adapter restart follows all of an adapter's
# changes, once: see Invoke-ProdPcSetup).
function Invoke-ProdPcAction {
    param($Action)
    switch ($Action.Kind) {
        'registry' { Set-ProdPcRegistryValue -Path $Action.Path -Name $Action.Name -Type $Action.Type -Value $Action.Wanted }
        'nic_keyword' { Set-NetAdapterAdvancedProperty -Name $Action.Adapter -RegistryKeyword $Action.Name -RegistryValue ([string]$Action.Wanted) -NoRestart }
        'nic_advanced' { Set-NetAdapterAdvancedProperty -Name $Action.Adapter -RegistryKeyword $Action.Name -RegistryValue ([string]$Action.Wanted) -NoRestart }
        'nic_value' { Set-ProdPcRegistryValue -Path $Action.Path -Name $Action.Name -Type 'String' -Value $Action.Wanted }
        'nic_pnp' { Set-ProdPcRegistryValue -Path $Action.Path -Name 'PnPCapabilities' -Type 'DWord' -Value $Action.Wanted }
        'power' {
            $set = Invoke-ProdPcNative -File 'powercfg.exe' -Arguments @('/setacvalueindex', 'SCHEME_CURRENT', 'SUB_PROCESSOR', 'CPMINCORES', [string]$Action.Wanted)
            if ($set.Code -ne 0) { throw "powercfg /setacvalueindex exited $($set.Code): $($set.Text)" }
            $activate = Invoke-ProdPcNative -File 'powercfg.exe' -Arguments @('/setactive', 'SCHEME_CURRENT')
            if ($activate.Code -ne 0) { throw "powercfg /setactive exited $($activate.Code): $($activate.Text)" }
        }
        'defender' {
            $preference = @{}
            $preference[$Action.Name] = $Action.Wanted
            Set-MpPreference @preference
        }
        'ndi_config' { Set-ProdPcNdiRudpOff -Path $Action.Path }
        'pnp_disable' { Disable-PnpDevice -InstanceId $Action.InstanceId -Confirm:$false }
        default { throw "unknown action kind '$($Action.Kind)'" }
    }
}

function Write-ProdPcReview {
    param($Actions, $Blockers, [string]$Prefix)
    foreach ($action in $Actions) {
        Write-Host ("{0} {1}  [{2}]" -f $Prefix, (Format-ProdPcAction $action), $action.Reason)
    }
    foreach ($blocker in $Blockers) {
        Write-Host ("BLOCKED {0}: {1}" -f $blocker.Code, $blocker.Text)
    }
}

# The whole run; returns the exit code.
function Invoke-ProdPcSetup {
    param([bool]$PlanOnly, [string]$FactsPath, [string]$SavePath, [string]$StandardSource = '')
    try {
        if ($FactsPath -ne '') {
            if (-not $PlanOnly) {
                Write-Host 'setup-prod-pc: -FactsJson plans from a facts file and never applies: add -Plan'
                return 2
            }
            if ($StandardSource -eq '') {
                Write-Host "setup-prod-pc: -FactsJson needs -NicStandard <file> (dstack's NIC standard the facts are judged by)"
                return 2
            }
            $standard = Read-ProdPcNicStandard -Source $StandardSource
            $facts = Get-Content -Raw -LiteralPath $FactsPath | ConvertFrom-Json
            Write-Host "setup-prod-pc: the production PC profile (issue 255), planned from $FactsPath"
        } else {
            if (-not (Test-ProdPcWindows)) {
                Write-Host 'setup-prod-pc: this is no Windows PC (plan from a facts file with -Plan -FactsJson)'
                return 3
            }
            if (-not (Test-ProdPcElevated)) {
                Write-Host 'setup-prod-pc: run it elevated (as Administrator): it reads and writes machine settings'
                return 3
            }
            Write-Host "setup-prod-pc: the production PC profile (issue 255) on $env:COMPUTERNAME"
            if ($StandardSource -eq '') { $StandardSource = Get-ProdPcNicStandardUrl }
            $standard = Read-ProdPcNicStandard -Source $StandardSource
            $facts = Read-ProdPcFacts -Standard $standard
        }
        Write-Host "setup-prod-pc: dstack's NIC standard version $(Get-ProdPcField $standard 'version') from $StandardSource"
        if ($SavePath -ne '') {
            ConvertTo-Json -InputObject $facts -Depth 20 | Set-Content -LiteralPath $SavePath -Encoding UTF8
            Write-Host "setup-prod-pc: the facts are in $SavePath"
        }
        $facts = Add-ProdPcFactsStandard -Facts $facts -Standard $standard
        $soundgrid = Get-ProdPcField $facts 'soundgrid'
        if ($true -eq (Get-ProdPcField $soundgrid 'installed')) {
            Write-Host "setup-prod-pc: SoundGrid's preferences: $(Get-ProdPcField $soundgrid 'preferences_path') (user $(Get-ProdPcField $soundgrid 'preferences_user'))"
        }
        $review = Get-ProdPcReview -Facts $facts
        $actions = @($review.Actions)
        $blockers = @($review.Blockers)
        if ($PlanOnly) {
            Write-ProdPcReview -Actions $actions -Blockers $blockers -Prefix 'PLAN '
            if ($actions.Count -eq 0 -and $blockers.Count -eq 0) {
                Write-Host 'setup-prod-pc: nothing to change - this PC has the production profile'
            } else {
                Write-Host "setup-prod-pc: plan: $($actions.Count) change(s), $($blockers.Count) blocker(s); nothing was changed (-Plan)"
            }
            return 0
        }
        if ($actions.Count -eq 0 -and $blockers.Count -eq 0) {
            Write-Host 'setup-prod-pc: nothing to change - this PC has the production profile'
            return 0
        }
        if ($actions.Count -eq 0) {
            Write-ProdPcReview -Actions $actions -Blockers $blockers -Prefix 'SET  '
            Write-Host "setup-prod-pc: FAILED - nothing to change, but $($blockers.Count) blocker(s) the operator must resolve (see the lines above)"
            return 1
        }

        $failures = New-Object System.Collections.Generic.List[string]
        $restart = [ordered]@{}
        foreach ($action in $actions) {
            Write-Host ("SET   {0}  [{1}]" -f (Format-ProdPcAction $action), $action.Reason)
            try {
                Invoke-ProdPcAction -Action $action
                if ($action.Kind -like 'nic_*') { $restart[$action.Adapter] = $true }
            } catch {
                $failures.Add("$(Format-ProdPcAction $action): $($_.Exception.Message)")
                Write-Host "FAIL  $(Format-ProdPcAction $action): $($_.Exception.Message)"
            }
        }
        foreach ($adapterName in @($restart.Keys)) {
            Write-Host "RESTART adapter '$adapterName' (once, for its new settings)"
            try {
                Restart-NetAdapter -Name $adapterName -Confirm:$false
            } catch {
                $failures.Add("the restart of adapter '$adapterName': $($_.Exception.Message)")
                Write-Host "FAIL  the restart of adapter '$adapterName': $($_.Exception.Message)"
            }
        }

        # Re-read and verify. Windows applies some changes a moment later
        # (Defender's status after Set-MpPreference): at most 3 reads, 5 s
        # apart, while something applied still reads otherwise or a new
        # blocker shows.
        $applied = @{}
        foreach ($action in $actions) { $applied[(Get-ProdPcActionKey $action)] = $action }
        $blockedBefore = @($blockers | ForEach-Object { $_.Code })
        $left = @()
        $leftBlockers = @()
        $afterFacts = $null
        for ($read = 1; $read -le 3; $read++) {
            $afterFacts = Add-ProdPcFactsStandard -Facts (Read-ProdPcFacts -Standard $standard) -Standard $standard
            $after = Get-ProdPcReview -Facts $afterFacts
            $left = @($after.Actions)
            $leftBlockers = @($after.Blockers)
            $pending = @($left | Where-Object { $applied.ContainsKey((Get-ProdPcActionKey $_)) })
            $newBlockers = @($leftBlockers | Where-Object { $blockedBefore -notcontains $_.Code })
            if ($pending.Count -eq 0 -and $newBlockers.Count -eq 0) { break }
            if ($read -lt 3) {
                Write-Host 'setup-prod-pc: something still reads otherwise - reading again in 5 s'
                Start-Sleep -Seconds 5
            }
        }
        $leftByKey = @{}
        foreach ($action in $left) { $leftByKey[(Get-ProdPcActionKey $action)] = $action }
        $mismatches = 0
        foreach ($action in $actions) {
            $still = $leftByKey[(Get-ProdPcActionKey $action)]
            if ($null -eq $still) {
                Write-Host "OK    $(Format-ProdPcAction $action)"
            } else {
                $mismatches++
                Write-Host "FAIL  $($action.Area) $($action.Name): reads $($still.Current) after the change, wanted $($action.Wanted)"
            }
        }
        foreach ($action in $left) {
            if (-not $applied.ContainsKey((Get-ProdPcActionKey $action))) {
                $mismatches++
                Write-Host "FAIL  $(Format-ProdPcAction $action): it differs now, it did not before"
            }
        }
        foreach ($blocker in $leftBlockers) {
            Write-Host ("BLOCKED {0}: {1}" -f $blocker.Code, $blocker.Text)
        }
        $defenderFailed = @($left | Where-Object { $_.Area -eq 'defender' }).Count -gt 0
        $tamper = Get-ProdPcField (Get-ProdPcField $afterFacts 'defender') 'tamper_protected'
        if ($defenderFailed -and $true -eq $tamper) {
            Write-Host 'setup-prod-pc: Tamper Protection is on and keeps Defender as it is: turn it off in Windows Security (Virus & threat protection > Manage settings > Tamper Protection), then run this again'
        }
        if ($failures.Count -eq 0 -and $mismatches -eq 0 -and $leftBlockers.Count -eq 0) {
            Write-Host "setup-prod-pc: $($actions.Count) change(s) applied and verified"
            return 0
        }
        Write-Host "setup-prod-pc: FAILED - $($failures.Count) error(s), $mismatches setting(s) not as wanted, $($leftBlockers.Count) blocker(s) (see the lines above)"
        return 1
    } catch {
        Write-Host "setup-prod-pc: FAILED - $($_.Exception.Message)"
        Write-Host "$($_.ScriptStackTrace)"
        return 1
    }
}

# ---------------------------------------------------------------------------
# Main
# ---------------------------------------------------------------------------
# The run's return code is its last output (nothing else is written to the
# output stream; a stray object would only precede it).
$exitCode = [int](@(Invoke-ProdPcSetup -PlanOnly $Plan.IsPresent -FactsPath $FactsJson -SavePath $SaveFacts -StandardSource $NicStandard)[-1])
$scriptFile = Get-Variable -Name PSCommandPath -ValueOnly -ErrorAction SilentlyContinue
if ($scriptFile) { exit $exitCode }
# Run through iex or a scriptblock: never `exit` (it would close the
# operator's window); the code is in $LASTEXITCODE.
$global:LASTEXITCODE = $exitCode
if ($exitCode -ne 0) { Write-Host "setup-prod-pc: exit code $exitCode" }
