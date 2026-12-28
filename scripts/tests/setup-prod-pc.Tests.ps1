# Issue 255 lane 2: scripts/setup-prod-pc.ps1, its pure plan and its parsing.
#
# Pester 5 under pwsh 7 on Linux (the CI job "Production PC setup (Pester +
# PSScriptAnalyzer)"). The script's functions are loaded from its syntax tree
# (nothing of the script runs at load: it reads and writes machine settings),
# the plan is computed from fixtures (scripts/tests/fixtures/prod-pc: PP and
# SNV as lane 1 read them live on 13.10.2026, a fresh PC), and the script
# itself runs in -Plan -FactsJson mode, the only mode that needs no Windows.

BeforeAll {
    Set-StrictMode -Version Latest
    $script:ScriptPath = Join-Path (Split-Path -Parent $PSScriptRoot) 'setup-prod-pc.ps1'
    $script:FixtureDir = Join-Path (Join-Path $PSScriptRoot 'fixtures') 'prod-pc'
    $tokens = $null
    $parseErrors = $null
    $ast = [System.Management.Automation.Language.Parser]::ParseFile($script:ScriptPath, [ref]$tokens, [ref]$parseErrors)
    if (@($parseErrors).Count -gt 0) { throw "setup-prod-pc.ps1 does not parse: $($parseErrors[0])" }
    $definitions = $ast.FindAll({ param($node) $node -is [System.Management.Automation.Language.FunctionDefinitionAst] }, $false)
    if (@($definitions).Count -lt 20) { throw "setup-prod-pc.ps1 defines only $(@($definitions).Count) functions" }
    foreach ($definition in $definitions) {
        . ([scriptblock]::Create($definition.Extent.Text))
    }

    # dstack's NIC standard at the pinned tag (issue 346): the script fetches
    # it, the tests read the copy the Rust test keeps byte-equal to the
    # pinned crate's file (prod_env_audio_wired_tests.rs).
    $script:NicStandardPath = Join-Path $script:FixtureDir 'nic-standard.json'
    $script:NicStandard = Read-ProdPcNicStandard -Source $script:NicStandardPath
    $script:Rtl8156Drivers = 'ovladac rtucx22x64.sys 11.19.602.2025 alebo novsi / rtu56cx22x64.sys 1156.22.113.2026 alebo novsi (RTL8156B)'

    # A fixture's facts with the standard the plan judges by.
    function Read-Fixture {
        param([string]$Name)
        $facts = Get-Content -Raw -LiteralPath (Join-Path $script:FixtureDir "$Name.json") | ConvertFrom-Json
        return (Add-ProdPcFactsStandard -Facts $facts -Standard $script:NicStandard)
    }

    # The facts through the JSON round trip every live read takes.
    function Copy-Facts {
        param($Facts)
        return (ConvertTo-Json -InputObject $Facts -Depth 20 | ConvertFrom-Json)
    }

    function Get-PlanLines {
        param($Facts)
        return @(Get-ProdPcPlan -Facts $Facts | ForEach-Object { "$($_.Area) $($_.Name)" })
    }

    # What Windows would read after the plan's changes: each action's wanted
    # value written into the facts, the way the apply writes it (the
    # registry type included; a Defender status that follows its
    # preferences).
    function Set-FactsAsApplied {
        param($Facts, $Actions)
        foreach ($action in $Actions) {
            switch ($action.Kind) {
                'registry' {
                    $entry = Find-ProdPcRegistryFact -Facts $Facts -Path $action.Path -Name $action.Name
                    if ($null -eq $entry) {
                        $entry = [pscustomobject]@{ path = $action.Path; name = $action.Name; kind = $null; value = $null }
                        $Facts.registry = @($Facts.registry) + $entry
                    }
                    $entry.kind = $action.Type
                    $entry.value = $action.Wanted
                }
                { $_ -eq 'nic_keyword' -or $_ -eq 'nic_pnp' } {
                    $adapter = @($Facts.soundgrid.adapters | Where-Object { $_.guid -eq $action.AdapterGuid })[0]
                    $adapter.settings | Add-Member -NotePropertyName $action.Name -NotePropertyValue ([string]$action.Wanted) -Force
                }
                { $_ -eq 'nic_value' -or $_ -eq 'nic_advanced' } {
                    $adapter = @($Facts.adapters | Where-Object { $_.guid -eq $action.AdapterGuid })[0]
                    $adapter.settings | Add-Member -NotePropertyName $action.Name -NotePropertyValue ([string]$action.Wanted) -Force
                }
                'power' { $Facts.power.cpmincores_ac = $action.Wanted }
                'ndi_config' { $Facts.ndi.rudp_send = $action.Wanted }
                'pnp_disable' { @($Facts.audio_dsp | Where-Object { $_.instance_id -eq $action.InstanceId })[0].enabled = $action.Wanted }
                'defender' { $Facts.defender.preferences.($action.Name) = $action.Wanted }
                default { throw "no fake apply for $($action.Kind)" }
            }
        }
        $Facts.defender.realtime_enabled = $false
    }

    $script:Pwsh = (Get-Process -Id $PID).Path
}

Describe 'ConvertTo-MacKey (the MAC rule of lane 1)' {
    It 'reads every spelling of one MAC as 12 lowercase hex digits' {
        foreach ($spelling in @('6c:24:08:e5:9c:91', '6C-24-08-E5-9C-91', '6C2408E59C91', ' 6c.24.08.e5.9c.91 ')) {
            ConvertTo-MacKey $spelling | Should -BeExactly '6c2408e59c91'
        }
    }
    It 'reads anything else as no MAC' {
        foreach ($text in @('', 'Ethernet 4', '6c:24:08:e5:9c', '6c:24:08:e5:9c:91:00', '6g:24:08:e5:9c:91', '6c 24 08 e5 9c 91')) {
            ConvertTo-MacKey $text | Should -BeNullOrEmpty
        }
        ConvertTo-MacKey $null | Should -BeNullOrEmpty
    }
    It 'shows a MAC with colons' {
        Format-MacKey '6c2408e59c91' | Should -BeExactly '6c:24:08:e5:9c:91'
    }
}

Describe 'Get-SoundGridPort (the preferences of lane 1)' {
    BeforeAll {
        $script:PpPreferences = (Read-Fixture 'pp').soundgrid.preferences
    }
    It "reads PP's preferences verbatim" {
        $port = Get-SoundGridPort $script:PpPreferences
        $port.State | Should -BeExactly 'set'
        $port.Mac | Should -BeExactly '6c2408e59c91'
    }
    It 'skips a byte order mark and takes any MAC spelling' {
        $text = [string][char]0xFEFF + $script:PpPreferences.Replace('6c:24:08:e5:9c:91', ' 6C-24-08-E5-9C-91 ')
        (Get-SoundGridPort $text).Mac | Should -BeExactly '6c2408e59c91'
    }
    It 'reads no port chosen as unset' {
        $element = '<LocalLanPort>6c:24:08:e5:9c:91</LocalLanPort>'
        foreach ($port in @('', '<LocalLanPort></LocalLanPort>', '<LocalLanPort>   </LocalLanPort>', '<LocalLanPort/>', '<LocalLanPort />')) {
            (Get-SoundGridPort $script:PpPreferences.Replace($element, $port)).State | Should -BeExactly 'unset' -Because $port
        }
        # A port outside <Configuration> is no choice of the driver's.
        $outside = '<Preferences><LocalLanPort>6c:24:08:e5:9c:91</LocalLanPort><Configuration><IOMode>0</IOMode></Configuration></Preferences>'
        (Get-SoundGridPort $outside).State | Should -BeExactly 'unset'
    }
    It 'reads malformed preferences as unreadable, saying why' {
        $element = '<LocalLanPort>6c:24:08:e5:9c:91</LocalLanPort>'
        $cases = @(
            @{ Text = ''; Why = 'no XML' },
            @{ Text = '<Preferences></Preferences>'; Why = '0 <Configuration>' },
            @{ Text = $script:PpPreferences.Replace('</Configuration>', ''); Why = 'no XML' },
            @{ Text = $script:PpPreferences.Replace('</Preferences>', '<Configuration></Configuration></Preferences>'); Why = '2 <Configuration>' },
            @{ Text = $script:PpPreferences.Replace($element, "$element<LocalLanPort>x</LocalLanPort>"); Why = 'twice' },
            @{ Text = $script:PpPreferences.Replace($element, '<LocalLanPort id="1">6c:24:08:e5:9c:91</LocalLanPort>'); Why = 'attributes' },
            @{ Text = $script:PpPreferences.Replace($element, "<!-- $element -->"); Why = 'comment' },
            @{ Text = $script:PpPreferences.Replace($element, '<LocalLanPort>Ethernet 4</LocalLanPort>'); Why = 'no MAC' }
        )
        foreach ($case in $cases) {
            $port = Get-SoundGridPort $case.Text
            $port.State | Should -BeExactly 'unreadable' -Because $case.Why
            $port.Why | Should -Match ([regex]::Escape($case.Why))
        }
    }
}

Describe 'Get-PnPCapabilitiesWanted (NDIS_DEVICE_DISABLE_PM = 0x08)' {
    It 'writes 24 for a missing value, 0 or no number' {
        foreach ($value in @($null, '0', 0, 'abc', '-8', '')) {
            Get-PnPCapabilitiesWanted $value | Should -Be 24 -Because "value '$value'"
        }
    }
    It 'holds any value with the bit set' {
        foreach ($value in @('8', '24', '280', 24, ' 24 ', '4294967295')) {
            Get-PnPCapabilitiesWanted $value | Should -BeNullOrEmpty -Because "value '$value'"
        }
    }
    It 'keeps the other bits and adds 0x08' {
        Get-PnPCapabilitiesWanted '16' | Should -Be 24
        Get-PnPCapabilitiesWanted '256' | Should -Be 264
        Get-PnPCapabilitiesWanted '1' | Should -Be 9
        Get-PnPCapabilitiesWanted '4294967287' | Should -Be 4294967295
    }
}

Describe 'ConvertTo-ProdPcUInt32 and ConvertTo-ProdPcInt32 (registry DWORDs)' {
    It 'reads a DWORD the registry gave as a signed Int32 as unsigned' {
        ConvertTo-ProdPcUInt32 ([int]-1) | Should -Be 4294967295
        ConvertTo-ProdPcUInt32 ([int64]4294967295) | Should -Be 4294967295
        ConvertTo-ProdPcUInt32 '6' | Should -Be 6
        ConvertTo-ProdPcUInt32 '+6' | Should -Be 6
    }
    It 'reads anything that is no DWORD as none' {
        foreach ($value in @($null, $true, 'High', '-1', '1.5', '4294967296', '0x10')) {
            ConvertTo-ProdPcUInt32 $value | Should -BeNullOrEmpty -Because "value '$value'"
        }
        ConvertTo-ProdPcUInt32 ([int64]4294967296) | Should -BeNullOrEmpty
        ConvertTo-ProdPcUInt32 ([double]1.5) | Should -BeNullOrEmpty
    }
    It 'writes 0xFFFFFFFF as the Int32 -1 New-ItemProperty takes' {
        ConvertTo-ProdPcInt32 ([uint32]4294967295) | Should -Be -1
        ConvertTo-ProdPcInt32 6 | Should -Be 6
        { ConvertTo-ProdPcInt32 'High' } | Should -Throw
    }
}

Describe 'Get-PowercfgAcIndex' {
    It 'reads the AC index by its label' {
        $text = @(
            'Power Scheme GUID: 8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c  (High performance)',
            '  Subgroup GUID: 54533251-82be-4824-96c1-47b60b740d00  (Processor power management)',
            '    Power Setting GUID: 0cc5b647-c1df-4637-891a-dec35c318583  (Processor performance core parking min cores)',
            '      Minimum Possible Setting: 0x00000000',
            '      Maximum Possible Setting: 0x00000064',
            '      Possible Settings increment: 0x00000001',
            '      Possible Settings units: %',
            '    Current AC Power Setting Index: 0x00000032',
            '    Current DC Power Setting Index: 0x00000064'
        ) -join "`n"
        Get-PowercfgAcIndex $text | Should -Be 50
    }
    It 'reads it by position on a localized Windows (AC, then DC, last)' {
        $text = "Minimalna hodnota: 0x00000000`nMaximalna hodnota: 0x00000064`nKrok: 0x00000001`nAC: 0x00000064`nDC: 0x0000000a"
        Get-PowercfgAcIndex $text | Should -Be 100
    }
    It 'reads nothing from output with no index' {
        Get-PowercfgAcIndex 'The power scheme, subgroup or setting specified does not exist.' | Should -BeNullOrEmpty
    }
}

Describe 'Get-ProdPcPlan' {
    It "plans nothing on PP: every value is already the production one" {
        $facts = Read-Fixture 'pp'
        @(Get-ProdPcPlan -Facts $facts) | Should -HaveCount 0
        @(Get-ProdPcBlockers -Facts $facts) | Should -HaveCount 0
    }

    It "plans exactly the Windows Update driver exclusion on SNV" {
        $facts = Read-Fixture 'snv'
        $plan = @(Get-ProdPcPlan -Facts $facts)
        $plan | Should -HaveCount 1
        $plan[0].Area | Should -BeExactly 'windows_update'
        $plan[0].Name | Should -BeExactly 'ExcludeWUDriversInQualityUpdate'
        $plan[0].Current | Should -BeExactly '(none)'
        $plan[0].Wanted | Should -Be 1
        $plan[0].Kind | Should -BeExactly 'registry'
        $plan[0].Path | Should -BeExactly 'HKLM:\SOFTWARE\Policies\Microsoft\Windows\WindowsUpdate'
        $plan[0].Type | Should -BeExactly 'DWord'
        $plan[0].Reason | Should -Not -BeNullOrEmpty
        @(Get-ProdPcBlockers -Facts $facts) | Should -HaveCount 0
    }

    It 'plans every action on a fresh PC, in order' {
        $facts = Read-Fixture 'fresh'
        Get-PlanLines $facts | Should -Be @(
            'windows_update NoAutoUpdate',
            'windows_update ExcludeWUDriversInQualityUpdate',
            'windows_store AutoDownload',
            'mmcss SystemResponsiveness',
            'mmcss NetworkThrottlingIndex',
            'mmcss Priority',
            'mmcss Scheduling Category',
            'soundgrid_nic *InterruptModeration',
            'soundgrid_nic *FlowControl',
            'soundgrid_nic *EEE',
            'soundgrid_nic EnableGreenEthernet',
            'soundgrid_nic PowerSavingMode',
            'soundgrid_nic GigaLite',
            'soundgrid_nic PnPCapabilities',
            'power CPMINCORES',
            'defender DisableRealtimeMonitoring',
            'defender DisableBehaviorMonitoring',
            'defender DisableIOAVProtection',
            'defender DisableScriptScanning',
            'defender MAPSReporting',
            'defender SubmitSamplesConsent',
            'defender_policy DisableRealtimeMonitoring',
            'defender_policy DisableBehaviorMonitoring',
            'defender_policy DisableOnAccessProtection',
            'defender_policy DisableScanOnRealtimeEnable',
            'defender_policy DisableIOAVProtection'
        )
        @(Get-ProdPcBlockers -Facts $facts) | Should -HaveCount 0
    }

    It "plans each fresh value's wanted one" {
        $plan = @(Get-ProdPcPlan -Facts (Read-Fixture 'fresh'))
        $byName = @{}
        foreach ($action in $plan) { $byName["$($action.Area) $($action.Name)"] = $action }
        $byName['mmcss NetworkThrottlingIndex'].Current | Should -BeExactly '10'
        $byName['mmcss NetworkThrottlingIndex'].Wanted | Should -Be 4294967295
        $byName['mmcss Scheduling Category'].Wanted | Should -BeExactly 'High'
        $byName['mmcss Scheduling Category'].Type | Should -BeExactly 'String'
        $byName['soundgrid_nic *FlowControl'].Current | Should -BeExactly '3'
        $byName['soundgrid_nic *FlowControl'].Wanted | Should -BeExactly '0'
        $byName['soundgrid_nic *FlowControl'].Adapter | Should -BeExactly 'Ethernet'
        $byName['soundgrid_nic *FlowControl'].Kind | Should -BeExactly 'nic_keyword'
        $byName['soundgrid_nic PnPCapabilities'].Current | Should -BeExactly '(none)'
        $byName['soundgrid_nic PnPCapabilities'].Wanted | Should -Be 24
        $byName['soundgrid_nic PnPCapabilities'].Path | Should -Match '\\0001$'
        $byName['power CPMINCORES'].Current | Should -Be 10
        $byName['power CPMINCORES'].Wanted | Should -Be 100
        $byName['defender DisableRealtimeMonitoring'].Wanted | Should -BeTrue
        $byName['defender MAPSReporting'].Wanted | Should -Be 0
        $byName['defender SubmitSamplesConsent'].Wanted | Should -Be 2
        $byName['defender_policy DisableOnAccessProtection'].Path | Should -BeExactly 'HKLM:\SOFTWARE\Policies\Microsoft\Windows Defender\Real-Time Protection'
        $byName['windows_store AutoDownload'].Current | Should -BeExactly '(none)'
        $byName['windows_store AutoDownload'].Wanted | Should -Be 2
        $byName['windows_store AutoDownload'].Path | Should -BeExactly 'HKLM:\SOFTWARE\Policies\Microsoft\WindowsStore'
        $byName['windows_store AutoDownload'].Type | Should -BeExactly 'DWord'
        $byName['windows_store AutoDownload'].Kind | Should -BeExactly 'registry'
    }

    It "plans the Store's AutoDownload 2 wherever it is not the DWORD 2 (issue 333)" {
        foreach ($case in @(
                @{ Kind = $null; Value = $null; Current = '(none)' },
                @{ Kind = 'DWord'; Value = 4; Current = '4' },
                @{ Kind = 'DWord'; Value = 1; Current = '1' },
                @{ Kind = 'String'; Value = '2'; Current = '2 (String)' })) {
            $facts = Read-Fixture 'pp'
            $entry = Find-ProdPcRegistryFact -Facts $facts -Path 'HKLM:\SOFTWARE\Policies\Microsoft\WindowsStore' -Name 'AutoDownload'
            $entry.kind = $case.Kind
            $entry.value = $case.Value
            $plan = @(Get-ProdPcPlan -Facts $facts)
            $plan | Should -HaveCount 1
            $plan[0].Area | Should -BeExactly 'windows_store'
            $plan[0].Name | Should -BeExactly 'AutoDownload'
            $plan[0].Current | Should -BeExactly $case.Current
            $plan[0].Wanted | Should -Be 2
        }
        # The plan's order: after Windows Update's two policies, before MMCSS.
        $facts = Read-Fixture 'fresh'
        $lines = @(Get-PlanLines $facts)
        [array]::IndexOf($lines, 'windows_store AutoDownload') | Should -Be 2
    }

    It 'plans nothing once its own changes are applied (a second run plans nothing)' {
        $facts = Read-Fixture 'fresh'
        Set-FactsAsApplied -Facts $facts -Actions @(Get-ProdPcPlan -Facts $facts)
        $after = Copy-Facts $facts
        @(Get-ProdPcPlan -Facts $after) | Should -HaveCount 0
        @(Get-ProdPcBlockers -Facts $after) | Should -HaveCount 0
    }

    It 'takes a value of another registry type as different' {
        $facts = Read-Fixture 'pp'
        $entry = Find-ProdPcRegistryFact -Facts $facts -Path 'HKLM:\SOFTWARE\Policies\Microsoft\Windows\WindowsUpdate\AU' -Name 'NoAutoUpdate'
        $entry.kind = 'String'
        $entry.value = '1'
        $plan = @(Get-ProdPcPlan -Facts $facts)
        $plan | Should -HaveCount 1
        $plan[0].Current | Should -BeExactly '1 (String)'
    }

    It "holds NetworkThrottlingIndex read as the Int32 -1 and a padded ' high '" {
        $facts = Read-Fixture 'pp'
        (Find-ProdPcRegistryFact -Facts $facts -Path 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Multimedia\SystemProfile' -Name 'NetworkThrottlingIndex').value = -1
        (Find-ProdPcRegistryFact -Facts $facts -Path 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Multimedia\SystemProfile\Tasks\Pro Audio' -Name 'Scheduling Category').value = ' high '
        @(Get-ProdPcPlan -Facts $facts) | Should -HaveCount 0
    }

    It 'plans a registry value a fixture does not list as missing' {
        $facts = Read-Fixture 'pp'
        $facts.registry = @($facts.registry | Where-Object { $_.name -ne 'Priority' })
        $plan = @(Get-ProdPcPlan -Facts $facts)
        $plan | Should -HaveCount 1
        $plan[0].Name | Should -BeExactly 'Priority'
        $plan[0].Current | Should -BeExactly '(none)'
    }

    It 'plans power with no core-parking value, and never a firewall profile that is on (issue 255)' {
        $facts = Read-Fixture 'pp'
        $facts.firewall.Public = $true
        $facts.power.cpmincores_ac = $null
        Get-PlanLines $facts | Should -Be @('power CPMINCORES')
        @(Get-ProdPcPlan -Facts $facts)[0].Current | Should -BeExactly '(none)'
    }
}

Describe 'Get-ProdPcPlan: the SoundGrid adapter' {
    It 'is not looked at when SoundGrid is not installed, whatever its preferences say' {
        $facts = Read-Fixture 'fresh'
        $facts.soundgrid.installed = $false
        $facts.soundgrid.preferences = $null
        @(Get-PlanLines $facts | Where-Object { $_ -like 'soundgrid_nic *' }) | Should -HaveCount 0
        @(Get-ProdPcBlockers -Facts $facts) | Should -HaveCount 0
    }

    It 'blocks when no port is chosen (no file), with lane 1 meaning' {
        $facts = Read-Fixture 'pp'
        $facts.soundgrid.preferences = $null
        $blockers = @(Get-ProdPcBlockers -Facts $facts)
        $blockers | Should -HaveCount 1
        $blockers[0].Code | Should -BeExactly 'soundgrid_port_unset'
        $blockers[0].Text | Should -Match 'SoundGrid nema zvoleny sietovy port - nastav ho v SoundGrid Studio / ovladaci'
        @(Get-ProdPcPlan -Facts $facts) | Should -HaveCount 0
    }

    It 'blocks when the chosen port is empty' {
        $facts = Read-Fixture 'pp'
        $facts.soundgrid.preferences = $facts.soundgrid.preferences.Replace('6c:24:08:e5:9c:91', '')
        @(Get-ProdPcBlockers -Facts $facts)[0].Code | Should -BeExactly 'soundgrid_port_unset'
    }

    It "blocks when the port's MAC is on no adapter, naming it" {
        $facts = Read-Fixture 'pp'
        $facts.soundgrid.preferences = $facts.soundgrid.preferences.Replace('6c:24:08:e5:9c:91', '6c:24:08:e5:9c:92')
        $blockers = @(Get-ProdPcBlockers -Facts $facts)
        $blockers | Should -HaveCount 1
        $blockers[0].Code | Should -BeExactly 'soundgrid_port_missing'
        $blockers[0].Text | Should -Match 'sietova karta s MAC 6c:24:08:e5:9c:92, ktoru ma ovladac SoundGrid zvolenu ako port, sa nenasla'
    }

    It 'blocks when the preferences cannot be read' {
        $facts = Read-Fixture 'pp'
        $facts.soundgrid.preferences = '<Preferences>'
        @(Get-ProdPcBlockers -Facts $facts)[0].Code | Should -BeExactly 'unreadable:soundgrid'
        $facts = Read-Fixture 'pp'
        $facts.soundgrid.preferences_error = 'the user S-1-5-21-1 has no profile on this PC'
        $blockers = @(Get-ProdPcBlockers -Facts $facts)
        $blockers[0].Code | Should -BeExactly 'unreadable:soundgrid'
        $blockers[0].Text | Should -Match 'has no profile'
    }

    It 'blocks when two adapters carry the MAC' {
        $facts = Read-Fixture 'pp'
        $facts.soundgrid.adapters[1].mac = '6C-24-08-E5-9C-91'
        @(Get-ProdPcBlockers -Facts $facts)[0].Code | Should -BeExactly 'unreadable:soundgrid'
    }

    It "finds the adapter by its permanent address when no current one matches" {
        $facts = Read-Fixture 'pp'
        $facts.soundgrid.adapters[0].mac = '02-00-00-00-00-01'
        $facts.soundgrid.adapters[0].settings.'*EEE' = '1'
        $plan = @(Get-ProdPcPlan -Facts $facts)
        $plan | Should -HaveCount 1
        $plan[0].Adapter | Should -BeExactly 'soundgrid-pcie'
        $plan[0].Name | Should -BeExactly '*EEE'
    }

    It "looks only at SoundGrid's own adapter (the Dante adapter's EEE is not its business)" {
        $facts = Read-Fixture 'pp'
        $facts.soundgrid.adapters[1].settings.'*EEE' | Should -BeExactly '1'
        @(Get-ProdPcPlan -Facts $facts) | Should -HaveCount 0
    }

    It 'blocks when the adapter has no instance in the network class' {
        $facts = Read-Fixture 'pp'
        $facts.soundgrid.adapters[0].class_key = $null
        $facts.soundgrid.adapters[0].settings = $null
        @(Get-ProdPcBlockers -Facts $facts)[0].Code | Should -BeExactly 'unreadable:soundgrid_nic'
    }

    It 'blocks on a required setting the driver lacks, and skips an optional one' {
        $facts = Read-Fixture 'pp'
        $settings = $facts.soundgrid.adapters[0].settings
        $settings.PSObject.Properties.Remove('*FlowControl')
        $settings.PSObject.Properties.Remove('GigaLite')
        $blockers = @(Get-ProdPcBlockers -Facts $facts)
        $blockers | Should -HaveCount 1
        $blockers[0].Code | Should -BeExactly 'soundgrid_nic_setting:flow_control'
        $blockers[0].Text | Should -Match '\*FlowControl chyba'
        @(Get-ProdPcPlan -Facts $facts) | Should -HaveCount 0
    }

    It "takes a setting's first name that exists, and a value that is no number as wrong" {
        $facts = Read-Fixture 'pp'
        $settings = $facts.soundgrid.adapters[0].settings
        $settings.PSObject.Properties.Remove('EnableGreenEthernet')
        $settings | Add-Member -NotePropertyName 'GreenEthernet' -NotePropertyValue 'on'
        $settings.PSObject.Properties.Remove('PowerSavingMode')
        $settings | Add-Member -NotePropertyName '*PowerSavingMode' -NotePropertyValue ' 0 '
        $plan = @(Get-ProdPcPlan -Facts $facts)
        $plan | Should -HaveCount 1
        $plan[0].Name | Should -BeExactly 'GreenEthernet'
        $plan[0].Current | Should -BeExactly 'on'
        $plan[0].Wanted | Should -BeExactly '0'
    }

    It 'ORs the power-management bit into another PnPCapabilities' {
        $facts = Read-Fixture 'pp'
        $facts.soundgrid.adapters[0].settings.PnPCapabilities = '256'
        $plan = @(Get-ProdPcPlan -Facts $facts)
        $plan | Should -HaveCount 1
        $plan[0].Kind | Should -BeExactly 'nic_pnp'
        $plan[0].Current | Should -BeExactly '256'
        $plan[0].Wanted | Should -Be 264
    }
}

Describe 'dstack''s NIC standard (issue 346: read, never copied)' {
    It 'is read at the pinned dstack tag, from its docs' {
        Get-ProdPcDstackTag | Should -Match '^v\d+\.\d+\.\d+$'
        Get-ProdPcNicStandardUrl | Should -BeExactly "https://raw.githubusercontent.com/zbynekdrlik/dstack/$(Get-ProdPcDstackTag)/docs/nic-standard.json"
    }

    It 'takes only the pinned file''s bytes from the fetch (a moved tag is refused)' {
        $bytes = [System.IO.File]::ReadAllBytes($script:NicStandardPath)
        { Assert-ProdPcNicStandardBytes -Bytes $bytes -Source 'pinned' } | Should -Not -Throw
        $changed = [byte[]]$bytes.Clone()
        $changed[$changed.Length - 2] = $changed[$changed.Length - 2] -bxor 1
        { Assert-ProdPcNicStandardBytes -Bytes $changed -Source 'moved' } | Should -Throw '*sha256*not the pinned*'
    }

    It 'refuses a file of another shape (never "nothing to set")' {
        $text = Get-Content -Raw -LiteralPath $script:NicStandardPath
        { ConvertFrom-ProdPcNicStandard -Text $text.Replace('dstack-nic-standard/2', 'dstack-nic-standard/3') } | Should -Throw '*schema*'
        foreach ($rule in @('eee', 'every_nic')) {
            $standard = $text | ConvertFrom-Json
            $standard.PSObject.Properties.Remove($rule)
            { ConvertFrom-ProdPcNicStandard -Text ($standard | ConvertTo-Json -Depth 20) } | Should -Throw "*no $rule rule*"
        }
        $standard = $text | ConvertFrom-Json
        $standard.adapters = @()
        { ConvertFrom-ProdPcNicStandard -Text ($standard | ConvertTo-Json -Depth 20) } | Should -Throw '*no adapters*'
    }

    It 'gives the two every-NIC rules'' keywords in the file''s order, each at its rule''s off values' {
        $raw = Get-Content -Raw -LiteralPath $script:NicStandardPath | ConvertFrom-Json
        $rules = @(Get-ProdPcWiredRules $script:NicStandard)
        @($rules | ForEach-Object { $_.Keyword }) | Should -Be (@($raw.eee.windows.keywords) + @($raw.every_nic.windows.keywords))
        @($rules | Where-Object { $_.Rule -eq 'every_nic' } | ForEach-Object { $_.Keyword }) | Should -Be @('*FlowControl', 'EnableExtraPowerSaving', 'GigaLite', '*SelectiveSuspend')
        foreach ($rule in $rules) { $rule.Off | Should -Be @($raw.($rule.Rule).windows.off) }
    }

    It 'finds an entry by its hardware id prefix, any case, Windows entries only' {
        foreach ($case in @(
                @('USB\VID_0BDA&PID_8156&REV_3104', 'rtl8156b-windows'),
                @('usb\vid_0bda&pid_8156\4f13005c8c', 'rtl8156b-windows'),
                @('USB\VID_0BDA&PID_8153\000001', 'rtl8153-windows'),
                @('PCI\VEN_10EC&DEV_8168&SUBSYS_0', 'rtl8125-rtl8168-windows'),
                @('RTK_VLANMP', 'realtek-vlan-windows'))) {
            (Find-ProdPcNicEntry -Standard $script:NicStandard -HardwareId $case[0]).id | Should -BeExactly $case[1] -Because $case[0]
        }
        foreach ($id in @('USB\VID_0BDA&PID_8157\1', 'PCI\VEN_8086&DEV_15F3\3', 'ROOT\NET\0000', '', '   ')) {
            Find-ProdPcNicEntry -Standard $script:NicStandard -HardwareId $id | Should -BeNullOrEmpty -Because $id
        }
        foreach ($case in @(@('USB\VID_0BDA&PID_8157\1', $true), @('PCI\VEN_10EC&DEV_1234', $true), @('RTK_X', $true), @('PCI\VEN_8086&DEV_15F3', $false), @('ROOT\NET\0000', $false))) {
            Test-ProdPcRealtek $case[0] | Should -Be $case[1] -Because $case[0]
        }
        # dstack's realtek() also knows one by its description: a hardware id
        # not read leaves the PnP device id, which may name no vendor.
        Test-ProdPcRealtek -HardwareId 'ROOT\NET\0000' -Description 'Realtek Gaming USB 2.5GbE Family Controller' | Should -BeTrue
        Test-ProdPcRealtek -HardwareId 'ROOT\NET\0000' -Description 'Intel(R) Ethernet Controller I225-V' | Should -BeFalse
        Test-ProdPcRealtek -HardwareId '' | Should -BeFalse
        Test-ProdPcRealtek -HardwareId 'ROOT\NET\0000' -Description 'USB Ethernet' -Provider 'Realtek' | Should -BeTrue
        Test-ProdPcRealtek -HardwareId 'ROOT\NET\0000' -Description 'USB Ethernet' -Provider 'Microsoft' | Should -BeFalse
    }

    It 'takes an entry''s registry values: every status but report, the normal profile, never the link' {
        $entry = Find-ProdPcNicEntry -Standard $script:NicStandard -HardwareId 'PCI\VEN_10EC&DEV_8125'
        $keys = @(Get-ProdPcEntryValues $entry | ForEach-Object { $_.Keyword })
        foreach ($left in @('link:speed', 'link:duplex', '*RSS', '*ReceiveBuffers', '*PriorityVlanTag', 'CLKREQ')) {
            $keys | Should -Not -Contain $left
        }
        $keys | Should -Contain 'ASPM'
        $pnp = @(Get-ProdPcEntryValues $entry | Where-Object { $_.Keyword -eq 'PnPCapabilities' })[0]
        $pnp.Compare | Should -BeExactly 'bits'
        $pnp.Expected | Should -Be @('8')
        $pnp.AbsentPasses | Should -BeFalse
        $rtl8156 = Find-ProdPcNicEntry -Standard $script:NicStandard -HardwareId 'USB\VID_0BDA&PID_8156'
        @(Get-ProdPcEntryValues $rtl8156 | Where-Object { $_.Keyword -eq '*JumboPacket' })[0].AbsentPasses | Should -BeTrue
    }

    It 'compares equals (any case, trimmed), bits and contains as the file says' {
        $want = { param($expected, $compare) [pscustomobject]@{ Expected = @($expected); Compare = $compare } }
        Test-ProdPcEntryValueHolds -Want (& $want @('2.5 Gbps', '1 Gbps') 'equals') -Value ' 1 GBPS ' | Should -BeTrue
        Test-ProdPcEntryValueHolds -Want (& $want @('8') 'equals') -Value '80' | Should -BeFalse
        foreach ($case in @(@('24', $true), @('8', $true), @('280', $true), @('16', $false), @('0', $false), @('on', $false))) {
            Test-ProdPcEntryValueHolds -Want (& $want @('8') 'bits') -Value $case[0] | Should -Be $case[1] -Because $case[0]
        }
        Test-ProdPcEntryValueHolds -Want (& $want @('Gbps') 'contains') -Value '2.5 gbps' | Should -BeTrue
        Test-ProdPcEntryValueHolds -Want (& $want @('Gbps') 'contains') -Value '100 Mbps' | Should -BeFalse
    }

    It 'names the drivers an entry allows, for the operator' {
        $entry = Find-ProdPcNicEntry -Standard $script:NicStandard -HardwareId 'USB\VID_0BDA&PID_8156'
        Format-ProdPcEntryDrivers $entry | Should -BeExactly $script:Rtl8156Drivers
    }

    It 'reads every keyword the standard names on Windows, and never a link' {
        $keywords = @(Get-ProdPcStandardKeywords $script:NicStandard)
        foreach ($keyword in @('*FlowControl', '*SelectiveSuspend', 'GreenEthernet', 'PendingTransmits', 'TransmitBufferLen', 'ASPM', 'PnPCapabilities')) {
            $keywords | Should -Contain $keyword
        }
        @($keywords | Where-Object { $_ -like 'link:*' }) | Should -HaveCount 0
        @($keywords | Sort-Object -Unique -CaseSensitive).Count | Should -Be $keywords.Count
    }

    It 'refuses to plan without the standard' {
        $facts = Read-Fixture 'fresh'
        $facts.PSObject.Properties.Remove('nic_standard')
        { Get-ProdPcPlan -Facts $facts } | Should -Throw '*NIC standard was not read*'
    }
}

Describe 'Get-ProdPcPlan: every wired adapter (issue 285, dstack''s NIC standard since issue 346)' {
    BeforeAll {
        function New-Adapter {
            param([string]$Name, [string]$Guid, [string]$Media = '802.3', [string]$Status = 'Up', $Settings = $null, [string]$PnpDeviceId = 'USB\VID_0BDA&PID_8153\000001')
            if ($null -eq $Settings) { $Settings = [pscustomobject]@{} }
            return [pscustomobject]@{
                name = $Name; guid = $Guid; description = $Name; mac = ''; permanent_mac = ''; media = $Media; status = $Status
                pnp_device_id = $PnpDeviceId
                class_key = "HKLM:\SYSTEM\CurrentControlSet\Control\Class\{4d36e972-e325-11ce-bfc1-08002be10318}\$Guid"
                settings = $Settings
            }
        }
        function Get-NicActions {
            param($Facts)
            return @(Get-ProdPcPlan -Facts $Facts | Where-Object { $_.Area -eq 'nic' })
        }
        function Get-EntryActions {
            param($Facts)
            return @(Get-NicActions $Facts | Where-Object { $_.Kind -eq 'nic_advanced' })
        }
        $script:Wired = @(Get-ProdPcWiredRules $script:NicStandard | ForEach-Object { $_.Keyword })
        # resolume-snv's 'Ethernet 4' (PnPDeviceID as read on 10.11.2026).
        $script:Rtl8156 = 'USB\VID_0BDA&PID_8156\4F13005C8C'
        # The RTL8156B entry's values the leg review sets: not an every-NIC
        # keyword, not PnPCapabilities, in the file's order.
        $entry = Find-ProdPcNicEntry -Standard $script:NicStandard -HardwareId $script:Rtl8156
        $script:LegValues = @(Get-ProdPcEntryValues $entry | Where-Object { $script:Wired -notcontains $_.Keyword -and $_.Keyword -ne 'PnPCapabilities' })
        # The entry's values a fresh driver must hold (absent fails), as planned.
        $script:LegRequired = @($script:LegValues | Where-Object { -not $_.AbsentPasses } | ForEach-Object { $_.Keyword })
        # The entry's keywords an every-NIC rule also names, absent failing.
        $script:LegRequiredShared = @(Get-ProdPcEntryValues $entry | Where-Object { $script:Wired -contains $_.Keyword -and -not $_.AbsentPasses } | ForEach-Object { $_.Keyword })
        # A carrier whose every leg value is at the standard's.
        function New-StandardSettings {
            $settings = [ordered]@{}
            foreach ($value in $script:LegValues) { $settings[$value.Keyword] = $value.Expected[0] }
            foreach ($keyword in $script:Wired) { $settings[$keyword] = '0' }
            $settings['PnPCapabilities'] = '24'
            return [pscustomobject]$settings
        }
    }

    It 'turns off every every-NIC keyword where the driver keyword list is unread, and stops Windows turning it off' {
        $facts = Read-Fixture 'fresh'
        $facts | Add-Member -NotePropertyName adapters -NotePropertyValue @(New-Adapter 'Dante' '0014') -Force
        $actions = Get-NicActions $facts
        $values = @($actions | Where-Object { $_.Kind -eq 'nic_value' })
        @($values | ForEach-Object { $_.Name }) | Should -Be $script:Wired
        @($values | Where-Object { $_.Wanted -ne '0' }) | Should -HaveCount 0
        $values[0].Adapter | Should -BeExactly 'Dante'
        $values[0].Path | Should -BeLike '*\0014'
        @($actions | Where-Object { $_.Kind -eq 'nic_pnp' -and $_.Name -eq 'PnPCapabilities' -and $_.Wanted -eq 24 }) | Should -HaveCount 1
    }

    # dstack v0.6.251's every_nic: a keyword the driver does not offer
    # passes (SongPlayer's old list wrote it into the class key regardless).
    It 'passes a keyword the driver does not offer and that has no value, and sets one that has a value' {
        $settings = [pscustomobject]@{ GigaLite = '1'; '*SelectiveSuspend' = '0' }
        $facts = Read-Fixture 'fresh'
        $adapter = New-Adapter 'Dante' '0014' -Settings $settings
        $adapter | Add-Member -NotePropertyName driver_keywords -NotePropertyValue @(' *eee ', '*FlowControl') -Force
        $facts | Add-Member -NotePropertyName adapters -NotePropertyValue @($adapter) -Force
        foreach ($read in @($facts, (Copy-Facts $facts))) {
            @(Get-NicActions $read | Where-Object { $_.Kind -eq 'nic_value' } | ForEach-Object { "$($_.Name) $($_.Current) $($_.Wanted)" }) | Should -Be @('*EEE (none) 0', '*FlowControl (none) 0', 'GigaLite 1 0')
        }
    }

    It 'sets a value that is on, and leaves one already off' {
        $settings = [pscustomobject]@{ '*EEE' = '1'; '*FlowControl' = '0'; PnPCapabilities = '24' }
        $facts = Read-Fixture 'fresh'
        $facts | Add-Member -NotePropertyName adapters -NotePropertyValue @(New-Adapter 'Dante' '0014' -Settings $settings) -Force
        $actions = Get-NicActions $facts
        @($actions | Where-Object { $_.Name -eq '*EEE' })[0].Current | Should -BeExactly '1'
        @($actions | Where-Object { $_.Name -eq '*FlowControl' }) | Should -HaveCount 0
        @($actions | Where-Object { $_.Name -eq 'PnPCapabilities' }) | Should -HaveCount 0
    }

    It 'no longer turns off the old where-present values (they are no every-NIC rule of the standard)' {
        $settings = [pscustomobject]@{ '*InterruptModeration' = '1'; PowerSavingMode = '1' }
        $facts = Read-Fixture 'fresh'
        $facts | Add-Member -NotePropertyName adapters -NotePropertyValue @(New-Adapter 'Ethernet' '0001' -Settings $settings) -Force
        @(Get-NicActions $facts | Where-Object { $_.Name -in @('*InterruptModeration', 'PowerSavingMode', '*PowerSavingMode') }) | Should -HaveCount 0
    }

    It 'leaves a radio and a disabled adapter alone' {
        $facts = Read-Fixture 'fresh'
        $facts | Add-Member -NotePropertyName adapters -NotePropertyValue @(
            (New-Adapter 'Wi-Fi' '0002' -Media 'Native 802.11'),
            (New-Adapter 'Off' '0003' -Status 'Disabled')
        ) -Force
        Get-NicActions $facts | Should -HaveCount 0
    }

    It 'blocks on a wired adapter with no key in the network class' {
        $adapter = New-Adapter 'Dante' '0014'
        $adapter.class_key = $null
        $facts = Read-Fixture 'fresh'
        $facts | Add-Member -NotePropertyName adapters -NotePropertyValue @($adapter) -Force
        @(Get-ProdPcBlockers -Facts $facts | ForEach-Object { $_.Code }) | Should -Contain 'unreadable:wired_nic'
    }

    It 'leaves an adapter that is not present alone (an unplugged USB adapter)' {
        $facts = Read-Fixture 'fresh'
        $facts | Add-Member -NotePropertyName adapters -NotePropertyValue @(New-Adapter 'Dante' '0014' -Status 'Not Present') -Force
        Get-NicActions $facts | Should -HaveCount 0
    }

    It 'never writes a required SoundGrid setting the driver lacks: it stays a blocker' {
        $facts = Read-Fixture 'pp'
        $sg = $facts.soundgrid.adapters[0]
        $sg.settings.PSObject.Properties.Remove('*FlowControl')
        $copy = [pscustomobject]@{}
        foreach ($p in $sg.settings.PSObject.Properties) { $copy | Add-Member -NotePropertyName $p.Name -NotePropertyValue $p.Value }
        $facts | Add-Member -NotePropertyName adapters -NotePropertyValue @(
            [pscustomobject]@{ name = $sg.name; guid = $sg.guid; description = $sg.name; mac = ''; permanent_mac = ''
                media = '802.3'; status = 'Up'; class_key = $sg.class_key; settings = $copy }
        ) -Force
        @(Get-ProdPcBlockers -Facts $facts | ForEach-Object { $_.Code }) | Should -Contain 'soundgrid_nic_setting:flow_control'
        @(Get-NicActions $facts | Where-Object { $_.Name -eq '*FlowControl' }) | Should -HaveCount 0
    }

    It 'plans nothing on the second run' {
        $facts = Read-Fixture 'fresh'
        $facts | Add-Member -NotePropertyName adapters -NotePropertyValue @(New-Adapter 'Dante' '0014') -Force
        $facts = Copy-Facts $facts
        foreach ($action in @(Get-NicActions $facts)) {
            $adapter = @($facts.adapters | Where-Object { $_.guid -eq $action.AdapterGuid })[0]
            $adapter.settings | Add-Member -NotePropertyName $action.Name -NotePropertyValue ([string]$action.Wanted) -Force
        }
        Get-NicActions $facts | Should -HaveCount 0
    }

    It 'does not act twice on what the SoundGrid review already acts on' {
        $facts = Read-Fixture 'pp'
        $port = @($facts.soundgrid.adapters | Where-Object { $_.mac -match '6[Cc].24.08.[Ee]5.9[Cc].91' })[0]
        $copy = $port | ConvertTo-Json -Depth 5 | ConvertFrom-Json
        $copy | Add-Member -NotePropertyName media -NotePropertyValue '802.3' -Force
        $copy | Add-Member -NotePropertyName status -NotePropertyValue 'Up' -Force
        $copy.settings | Add-Member -NotePropertyName '*EEE' -NotePropertyValue '1' -Force
        $port.settings | Add-Member -NotePropertyName '*EEE' -NotePropertyValue '1' -Force
        $facts | Add-Member -NotePropertyName adapters -NotePropertyValue @($copy) -Force
        $eee = @(Get-ProdPcPlan -Facts $facts | Where-Object { $_.Name -eq '*EEE' })
        $eee | Should -HaveCount 1
        $eee[0].Area | Should -BeExactly 'soundgrid_nic'
    }

    It 'sets every value of the RTL8156B entry on the adapter carrying the Dante leg, through its driver, last' {
        $settings = [pscustomobject]@{ PendingTransmits = '3'; TransmitBufferLen = '18' }
        $facts = Read-Fixture 'fresh'
        $facts | Add-Member -NotePropertyName adapters -NotePropertyValue @(New-Adapter 'Ethernet 4' '0014' -Settings $settings -PnpDeviceId $script:Rtl8156) -Force
        $facts | Add-Member -NotePropertyName dante_leg -NotePropertyValue $true -Force
        $own = Get-EntryActions $facts
        @($own | ForEach-Object { $_.Name }) | Should -Be @(@('PendingTransmits', 'TransmitBufferLen') + @($script:LegRequired | Where-Object { $_ -notin @('PendingTransmits', 'TransmitBufferLen') }))
        @($own | Select-Object -First 2 | ForEach-Object { "$($_.Name) $($_.Current) $($_.Wanted)" }) | Should -Be @('PendingTransmits 3 8', 'TransmitBufferLen 18 64')
        $own[0].Adapter | Should -BeExactly 'Ethernet 4'
        $own[0].AdapterGuid | Should -BeExactly '0014'
        # An absent value the standard lets be absent is left to the driver.
        @($own | Where-Object { $_.Name -in @('*JumboPacket', '*LsoV2IPv4', 'EnableUSBInterrupt', '*InterruptModeration') }) | Should -HaveCount 0
        # after every other value of the adapter, its restart covers them
        @(Get-NicActions $facts)[-1].Kind | Should -BeExactly 'nic_advanced'
    }

    # dstack#551 (standard version 13): on the leg the entry's absent decides
    # a keyword an every-NIC rule also names; absent = no value written. The
    # 11.19 RTL8156B driver declares none of them, so they are written to the
    # class key there (resolume-snv holds 0 for each); off the leg the
    # every-NIC rule alone lets them be absent.
    It 'writes the entry''s every-NIC keywords on the leg even where the driver does not offer them' {
        $shared = @($script:Wired | Where-Object { $script:LegRequiredShared -contains $_ })
        $shared.Count | Should -BeGreaterThan 0
        $settings = New-StandardSettings
        foreach ($keyword in $script:Wired) { $settings.PSObject.Properties.Remove($keyword) }
        $adapter = New-Adapter 'Ethernet 4' '0014' -Settings $settings -PnpDeviceId $script:Rtl8156
        $adapter | Add-Member -NotePropertyName driver_keywords -NotePropertyValue @($script:LegValues | ForEach-Object { $_.Keyword }) -Force
        $facts = Read-Fixture 'fresh'
        $facts | Add-Member -NotePropertyName adapters -NotePropertyValue @($adapter) -Force
        $facts | Add-Member -NotePropertyName dante_leg -NotePropertyValue $true -Force
        @(Get-NicActions $facts | Where-Object { $_.Kind -eq 'nic_value' } | ForEach-Object { "$($_.Name) $($_.Current) $($_.Wanted)" }) | Should -Be @($shared | ForEach-Object { "$_ (none) 0" })
        $facts.dante_leg = $false
        @(Get-NicActions $facts | Where-Object { $_.Kind -eq 'nic_value' }) | Should -HaveCount 0
    }

    It 'refuses a standard whose every-NIC off value the leg entry does not take' {
        $standard = $script:NicStandard | ConvertTo-Json -Depth 20 | ConvertFrom-Json
        $entry = Find-ProdPcNicEntry -Standard $standard -HardwareId $script:Rtl8156
        @($entry.values | Where-Object { $_.key -eq '*EEE' })[0].expected = '1'
        $adapter = New-Adapter 'Ethernet 4' '0014' -Settings (New-StandardSettings) -PnpDeviceId $script:Rtl8156
        $facts = Read-Fixture 'fresh'
        $facts | Add-Member -NotePropertyName adapters -NotePropertyValue @($adapter) -Force
        $facts | Add-Member -NotePropertyName dante_leg -NotePropertyValue $true -Force
        $facts | Add-Member -NotePropertyName nic_standard -NotePropertyValue $standard -Force
        { Get-ProdPcPlan -Facts $facts } | Should -Throw "*`*EEE is 0 by*entry wants '1'*"
    }

    It 'plans nothing on a carrier at the standard, and sets a value off it' {
        $facts = Read-Fixture 'fresh'
        $facts | Add-Member -NotePropertyName adapters -NotePropertyValue @(New-Adapter 'Ethernet 4' '0014' -Settings (New-StandardSettings) -PnpDeviceId $script:Rtl8156) -Force
        $facts | Add-Member -NotePropertyName dante_leg -NotePropertyValue $true -Force
        Get-NicActions $facts | Should -HaveCount 0
        @(Get-ProdPcBlockers -Facts $facts | Where-Object { $_.Code -ne 'firewall_off_with_dante_leg' }) | Should -HaveCount 0
        $facts.adapters[0].settings.PendingTransmits = '128'
        $facts.adapters[0].settings.'*JumboPacket' = '9014'
        @(Get-EntryActions $facts | ForEach-Object { "$($_.Name) $($_.Current) $($_.Wanted)" }) | Should -Be @('PendingTransmits 128 8', '*JumboPacket 9014 1514')
    }

    It 'matches the entry by the first hardware id before the PnP device id' {
        $facts = Read-Fixture 'fresh'
        $adapter = New-Adapter 'Ethernet 4' '0014' -Settings ([pscustomobject]@{ PendingTransmits = '3' }) -PnpDeviceId 'ROOT\NET\0000'
        $facts | Add-Member -NotePropertyName adapters -NotePropertyValue @($adapter) -Force
        $facts | Add-Member -NotePropertyName dante_leg -NotePropertyValue $true -Force
        Get-EntryActions $facts | Should -HaveCount 0
        $adapter | Add-Member -NotePropertyName hardware_id -NotePropertyValue 'USB\VID_0BDA&PID_8156&REV_3104' -Force
        @(Get-EntryActions $facts | ForEach-Object { $_.Name })[0] | Should -BeExactly 'PendingTransmits'
        # Realtek's VLAN adapter: an entry with no values, nothing to set or block.
        $adapter.hardware_id = 'RTK_VLANMP'
        Get-EntryActions $facts | Should -HaveCount 0
        @(Get-ProdPcBlockers -Facts $facts | Where-Object { $_.Code -ne 'firewall_off_with_dante_leg' }) | Should -HaveCount 0
    }

    It 'blocks a Realtek adapter the standard has no entry for, on the leg only' {
        $facts = Read-Fixture 'fresh'
        $facts | Add-Member -NotePropertyName adapters -NotePropertyValue @(New-Adapter 'Ethernet 4' '0014' -PnpDeviceId 'USB\VID_0BDA&PID_8157\1') -Force
        $facts | Add-Member -NotePropertyName dante_leg -NotePropertyValue $true -Force
        $none = @(Get-ProdPcBlockers -Facts $facts | Where-Object { $_.Code -eq 'dante_nic_no_standard' })
        $none | Should -HaveCount 1
        $none[0].Text | Should -BeExactly "sietova karta 'Ethernet 4' nesie Dante a standard sietovych kariet (dstack) pre jej cip (USB\VID_0BDA&PID_8157\1) nema zaznam - dstack ju musi zmerat a doplnit"
        $facts.adapters[0].pnp_device_id = 'PCI\VEN_8086&DEV_15F3\3'
        @(Get-ProdPcBlockers -Facts $facts | Where-Object { $_.Code -ne 'firewall_off_with_dante_leg' }) | Should -HaveCount 0
        $facts.adapters[0].pnp_device_id = 'USB\VID_0BDA&PID_8157\1'
        $facts.dante_leg = $false
        @(Get-ProdPcBlockers -Facts $facts) | Should -HaveCount 0
    }

    It 'never sets an entry''s value on another adapter, off the leg, or with two adapters up' {
        $settings = [pscustomobject]@{ PendingTransmits = '3'; TransmitBufferLen = '18' }
        $facts = Read-Fixture 'fresh'
        $facts | Add-Member -NotePropertyName dante_leg -NotePropertyValue $true -Force
        $facts | Add-Member -NotePropertyName adapters -NotePropertyValue @(
            (New-Adapter 'Ethernet 4' '0014' -Settings $settings -PnpDeviceId $script:Rtl8156),
            (New-Adapter 'Ethernet 5' '0015' -Status 'Disconnected' -Settings ($settings | ConvertTo-Json | ConvertFrom-Json) -PnpDeviceId 'USB\VID_0BDA&PID_8156\2')
        ) -Force
        Get-ProdPcDanteCarrier $facts | Should -BeExactly '0014'
        @(Get-EntryActions $facts | ForEach-Object { $_.AdapterGuid } | Sort-Object -Unique) | Should -Be @('0014')
        # Two adapters up: which one carries the leg is not known, none is set.
        $facts.adapters[1].status = 'Up'
        Get-ProdPcDanteCarrier $facts | Should -BeNullOrEmpty
        Get-EntryActions $facts | Should -HaveCount 0
        # The leg's own adapter (a native NIC named Dante70) carries it.
        $facts.adapters[1].name = 'Dante70'
        Get-ProdPcDanteCarrier $facts | Should -BeExactly '0015'
        @(Get-EntryActions $facts | ForEach-Object { $_.AdapterGuid } | Sort-Object -Unique) | Should -Be @('0015')
        # No leg: none.
        $facts.dante_leg = $false
        Get-ProdPcDanteCarrier $facts | Should -BeNullOrEmpty
        Get-EntryActions $facts | Should -HaveCount 0
    }

    It 'knows a Dante leg only by the facts'' dante_leg true' {
        foreach ($case in @(@($true, $true), @($false, $false), @('true', $false), @($null, $false))) {
            $facts = [pscustomobject]@{ dante_leg = $case[0] }
            Test-ProdPcDanteLeg $facts | Should -Be $case[1] -Because "$($case[0])"
        }
        Test-ProdPcDanteLeg ([pscustomobject]@{}) | Should -BeFalse
    }

    # Issue 337: on the adapter carrying the Dante leg a keyword the driver
    # does not offer is a driver not the standard's: a blocker naming the
    # standard's drivers (the script never installs a driver), and that
    # keyword is never set.
    It 'blocks a driver that lacks an entry keyword on the adapter carrying the Dante leg, once' {
        $facts = Read-Fixture 'fresh'
        $facts | Add-Member -NotePropertyName dante_leg -NotePropertyValue $true -Force
        $settings = New-StandardSettings
        $settings.PSObject.Properties.Remove('PendingTransmits')
        $settings.PSObject.Properties.Remove('TransmitBufferLen')
        $facts | Add-Member -NotePropertyName adapters -NotePropertyValue @(New-Adapter 'Ethernet 4' '0014' -Settings $settings -PnpDeviceId $script:Rtl8156) -Force
        # Matched like the gate's list: trimmed, case ignored.
        $offered = @(@($script:LegValues | ForEach-Object { $_.Keyword } | Where-Object { $_ -ne 'TransmitBufferLen' }) | ForEach-Object { " $($_.ToLowerInvariant()) " })
        $facts.adapters[0] | Add-Member -NotePropertyName driver_keywords -NotePropertyValue $offered -Force
        foreach ($read in @($facts, (Copy-Facts $facts))) {
            @(Get-EntryActions $read | ForEach-Object { "$($_.Name) $($_.Current) $($_.Wanted)" }) | Should -Be @('PendingTransmits (none) 8')
            $old = @(Get-ProdPcBlockers -Facts $read | Where-Object { $_.Code -eq 'dante_nic_driver_old' })
            $old | Should -HaveCount 1
            $old[0].Text | Should -BeExactly "sietova karta 'Ethernet 4' nesie Dante a jej ovladac nie je podla standardu sietovych kariet (dstack): neponuka TransmitBufferLen - nainstaluj $script:Rtl8156Drivers (this script never installs a driver)"
            $old[0].AdapterGuid | Should -BeExactly '0014'
        }
        # A value left in the registry is not set through a driver that does
        # not offer its keyword (it would refuse it): still only the blocker.
        $facts.adapters[0].settings | Add-Member -NotePropertyName TransmitBufferLen -NotePropertyValue '18' -Force
        @(Get-EntryActions $facts | ForEach-Object { $_.Name }) | Should -Be @('PendingTransmits')
        # A keyword the standard lets be absent and the driver does not offer: nothing.
        $facts.adapters[0].driver_keywords = @($offered | Where-Object { $_.Trim() -ne '*jumbopacket' })
        $facts.adapters[0].settings.PSObject.Properties.Remove('*JumboPacket')
        @(Get-ProdPcBlockers -Facts $facts | Where-Object { $_.Code -eq 'dante_nic_driver_old' })[0].Text | Should -Match 'neponuka TransmitBufferLen - '
        # The keyword list not read (an older capture): taken as offered.
        $facts.adapters[0].PSObject.Properties.Remove('driver_keywords')
        @(Get-ProdPcBlockers -Facts $facts | Where-Object { $_.Code -eq 'dante_nic_driver_old' }) | Should -HaveCount 0
    }

    It 'ORs an entry''s bits into the value read, and blocks a contains value it cannot write' {
        $standard = Copy-Facts $script:NicStandard
        $entry = @($standard.adapters | Where-Object { $_.id -eq 'rtl8156b-windows' })[0]
        $entry.values = @($entry.values) + @(
            [pscustomobject]@{ key = 'BitsKey'; expected = '8'; compare = 'bits' },
            [pscustomobject]@{ key = 'TextKey'; expected = 'Auto'; compare = 'contains' })
        $settings = New-StandardSettings
        $settings | Add-Member -NotePropertyName BitsKey -NotePropertyValue '16'
        $settings | Add-Member -NotePropertyName TextKey -NotePropertyValue 'Off'
        $facts = Read-Fixture 'fresh'
        $facts.nic_standard = $standard
        $facts | Add-Member -NotePropertyName dante_leg -NotePropertyValue $true -Force
        $facts | Add-Member -NotePropertyName adapters -NotePropertyValue @(New-Adapter 'Ethernet 4' '0014' -Settings $settings -PnpDeviceId $script:Rtl8156) -Force
        @(Get-EntryActions $facts | ForEach-Object { "$($_.Name) $($_.Current) $($_.Wanted)" }) | Should -Be @('BitsKey 16 24')
        $text = @(Get-ProdPcBlockers -Facts $facts | Where-Object { $_.Code -eq 'wired_nic_value:TextKey' })
        $text | Should -HaveCount 1
        $text[0].Text | Should -BeExactly "sietova karta 'Ethernet 4': TextKey je 'Off', standard chce hodnotu s 'Auto' - nastav ju rucne"
        $settings.BitsKey = '24'
        $settings.TextKey = 'Auto Negotiation'
        Get-EntryActions $facts | Should -HaveCount 0
        @(Get-ProdPcBlockers -Facts $facts | Where-Object { $_.Code -ne 'firewall_off_with_dante_leg' }) | Should -HaveCount 0
    }

    It 'never blocks the old driver off the Dante leg or on an adapter with no entry values' {
        $facts = Read-Fixture 'pp-dante-old-driver'
        $facts.dante_leg = $false
        @(Get-ProdPcBlockers -Facts $facts) | Should -HaveCount 0
        @(Get-ProdPcPlan -Facts $facts) | Should -HaveCount 0
        # The same keyword list on an adapter that is no Realtek chip: only
        # the firewall's blocker is left (issue 340: a leg, every profile off).
        $facts = Read-Fixture 'pp-dante-old-driver'
        $facts.adapters[1].pnp_device_id = 'PCI\VEN_8086&DEV_15F3\3'
        $facts.adapters[1].description = 'Intel(R) Ethernet Controller I225-V'
        @(Get-ProdPcBlockers -Facts $facts | ForEach-Object { $_.Code }) | Should -Be @('firewall_off_with_dante_leg')
        # A Realtek chip by its description alone (dstack's realtek()) with no
        # entry is the operator's: the gate names it, so does the script.
        $facts.adapters[1].description = 'Realtek Gaming USB 2.5GbE Family Controller'
        @(Get-ProdPcBlockers -Facts $facts | ForEach-Object { $_.Code }) | Should -Be @('firewall_off_with_dante_leg', 'dante_nic_no_standard')
    }

    It 'blocks PP with a Dante leg on the inbox driver and plans nothing (issue 337)' {
        $facts = Read-Fixture 'pp-dante-old-driver'
        foreach ($read in @($facts, (Copy-Facts $facts))) {
            Get-ProdPcDanteCarrier $read | Should -BeExactly '{0B5E0000-0000-4000-8000-000000000002}'
            @(Get-ProdPcPlan -Facts $read) | Should -HaveCount 0
            # Issue 340: PP ran that leg with every firewall profile off too.
            $blockers = @(Get-ProdPcBlockers -Facts $read)
            @($blockers | ForEach-Object { $_.Code }) | Should -Be @('firewall_off_with_dante_leg', 'dante_nic_driver_old')
            $blockers[1].Text | Should -BeExactly "sietova karta 'Ethernet 4' nesie Dante a jej ovladac nie je podla standardu sietovych kariet (dstack): neponuka PendingTransmits, TransmitBufferLen - nainstaluj $script:Rtl8156Drivers (this script never installs a driver)"
        }
    }

    # PP as read on 11.11.2026 (issue 255, deploy run 42981086181): no Dante
    # output and no Dante70, soundgrid-pcie (Realtek PCIe, rt640x64)
    # Disconnected, 'Ethernet 4' an RTL8156 on driver 11.4.211.2022 without
    # PendingTransmits / TransmitBufferLen, Up (its LAN, the default route),
    # Wi-Fi Disconnected, every firewall profile off. Dante is only one audio
    # path (the owner): nothing of Dante, the VLAN or the two networks acts.
    It 'plans nothing and blocks nothing on PP (no Dante leg)' {
        $facts = Read-Fixture 'pp'
        $zero = [ordered]@{}
        foreach ($k in @('*FlowControl', '*EEE', 'EEE', 'EnableGreenEthernet', 'AdvancedEEE')) { $zero[$k] = '0' }
        $zero['PnPCapabilities'] = '24'
        $sg = $facts.soundgrid.adapters[0] | ConvertTo-Json -Depth 5 | ConvertFrom-Json
        $sg | Add-Member -NotePropertyName media -NotePropertyValue '802.3' -Force
        $sg | Add-Member -NotePropertyName status -NotePropertyValue 'Disconnected' -Force
        $sg | Add-Member -NotePropertyName pnp_device_id -NotePropertyValue 'PCI\VEN_10EC&DEV_8168&SUBSYS_0' -Force
        foreach ($k in $script:Wired) { $sg.settings | Add-Member -NotePropertyName $k -NotePropertyValue '0' -Force }
        $usb = New-Adapter 'Ethernet 4' '{0B5E0000-0000-4000-8000-000000000002}' -Settings ([pscustomobject]$zero) -PnpDeviceId 'USB\VID_0BDA&PID_8156\4F1300131B'
        $usb | Add-Member -NotePropertyName driver_keywords -NotePropertyValue @('*FlowControl', '*EEE', 'EEE', 'EnableGreenEthernet', 'AdvancedEEE', 'PendingReceives', 'ReceiveBufferLen') -Force
        $wifi = New-Adapter 'Wi-Fi' '{F1000000-0000-4000-8000-000000000003}' -Media 'Native 802.11' -Status 'Disconnected'
        $facts | Add-Member -NotePropertyName adapters -NotePropertyValue @($sg, $usb, $wifi) -Force
        $facts | Add-Member -NotePropertyName dante_leg -NotePropertyValue $false -Force
        foreach ($read in @($facts, (Copy-Facts $facts))) {
            Get-ProdPcDanteCarrier $read | Should -BeNullOrEmpty
            @(Get-ProdPcPlan -Facts $read) | Should -HaveCount 0
            @(Get-ProdPcBlockers -Facts $read) | Should -HaveCount 0
        }
    }

    It 'reads a Dante leg only from a Dante70 that is there and on' {
        foreach ($case in @(
                @('Up', $true), @('Disconnected', $true), @('Not Present', $false), @('Disabled', $false))) {
            $script:Status = $case[0]
            function Get-NetAdapter {
                param([switch]$IncludeHidden)
                [pscustomobject]@{ Name = 'Ethernet 4'; Status = 'Up' }
                [pscustomobject]@{ Name = 'Dante70'; Status = $script:Status }
            }
            Read-ProdPcDanteLeg | Should -Be $case[1] -Because $case[0]
        }
        function Get-NetAdapter { param([switch]$IncludeHidden) [pscustomobject]@{ Name = 'Ethernet 4'; Status = 'Up' } }
        Read-ProdPcDanteLeg | Should -BeFalse
    }

    It 'applies an entry value through the driver, never around it' {
        $script:Set = @()
        function Set-NetAdapterAdvancedProperty {
            param([string]$Name, [string]$RegistryKeyword, [string]$RegistryValue, [switch]$NoRestart)
            $script:Set += "$Name|$RegistryKeyword|$RegistryValue|$NoRestart"
        }
        $action = New-ProdPcAction -Area 'nic' -Name 'PendingTransmits' -Current '3' -Wanted '8' -Reason 'r' -Kind 'nic_advanced' -Target @{ Adapter = 'Ethernet 4'; AdapterGuid = '0014'; Path = 'HKLM:\x'; Type = 'String' }
        Invoke-ProdPcAction -Action $action
        $script:Set | Should -Be @('Ethernet 4|PendingTransmits|8|True')
    }
}

Describe 'Get-ProdPcPlan: Defender' {
    It "leaves Defender's preferences alone when its service is stopped or missing, its policy keys not" {
        foreach ($service in @('Stopped', 'missing')) {
            $facts = Read-Fixture 'fresh'
            $facts.defender.service = $service
            $lines = @(Get-PlanLines $facts)
            @($lines | Where-Object { $_ -like 'defender *' }) | Should -HaveCount 0 -Because $service
            @($lines | Where-Object { $_ -like 'defender_policy *' }) | Should -HaveCount 5 -Because $service
            @(Get-ProdPcBlockers -Facts $facts) | Should -HaveCount 0
        }
    }

    It 'blocks on a WinDefend service that is neither running nor stopped' {
        $facts = Read-Fixture 'pp'
        $facts.defender.service = 'StartPending'
        @(Get-ProdPcBlockers -Facts $facts)[0].Code | Should -BeExactly 'unreadable:defender'
    }

    It 'blocks when real-time protection stays on with every setting off, naming Tamper Protection' {
        $facts = Read-Fixture 'pp'
        $facts.defender.realtime_enabled = $true
        $facts.defender.tamper_protected = $true
        $blockers = @(Get-ProdPcBlockers -Facts $facts)
        $blockers | Should -HaveCount 1
        $blockers[0].Code | Should -BeExactly 'defender_realtime_on'
        $blockers[0].Text | Should -Match 'Tamper Protection is on'
        $facts.defender.tamper_protected = $false
        @(Get-ProdPcBlockers -Facts $facts)[0].Text | Should -Not -Match 'Tamper'
    }

    It 'does not block real-time protection while a Defender change is still planned' {
        $facts = Read-Fixture 'fresh'
        $facts.defender.realtime_enabled | Should -BeTrue
        @(Get-ProdPcBlockers -Facts $facts) | Should -HaveCount 0
    }

    It 'takes a preference of the wrong type as different' {
        $facts = Read-Fixture 'pp'
        $facts.defender.preferences.DisableScriptScanning = 1
        $facts.defender.preferences.SubmitSamplesConsent = 0
        Get-PlanLines $facts | Should -Be @('defender DisableScriptScanning', 'defender SubmitSamplesConsent')
    }
}

Describe 'Get-ProdPcBlockers: the firewall (issue 255, dstack#155)' {
    BeforeAll {
        # The facts' blocker codes.
        function Get-BlockerCodes {
            param($Facts)
            return @(Get-ProdPcBlockers -Facts $Facts | ForEach-Object { $_.Code })
        }
        # SNV with a firewall that is on and follows nothing of the standard
        # (Windows' own default actions, no group rule).
        function Get-PlainOnFacts {
            $facts = Read-Fixture 'snv'
            foreach ($p in @('Domain', 'Private', 'Public')) {
                $facts.firewall_standard.defaults.$p.inbound = 'Block'
            }
            $facts.firewall_standard.block_rules = @()
            $facts.firewall_standard.group_rules = @()
            return $facts
        }
    }

    It "holds dstack's 12 rules in any order, and no longer the 10 before v0.6.295 (issues 401, 409)" {
        $facts = Read-Fixture 'snv'
        @($facts.firewall_standard.group_rules | ForEach-Object { $_.display_name } | Sort-Object) | Should -Be @(Get-ProdPcDanteLegRuleNames | Sort-Object)
        Get-BlockerCodes $facts | Should -HaveCount 0
        Get-BlockerCodes (Copy-Facts $facts) | Should -HaveCount 0
        $facts.firewall_standard.group_rules = @($facts.firewall_standard.group_rules | Sort-Object { $_.display_name } -Descending)
        Get-BlockerCodes $facts | Should -HaveCount 0
        # The 10 of dante-leg.ps1 before v0.6.295: no UDP out rule.
        $facts.firewall_standard.group_rules = @($facts.firewall_standard.group_rules | Where-Object { $_.display_name -notlike 'dstack Dante leg: UDP out*' })
        $facts.firewall_standard.group_rules | Should -HaveCount 10
        Get-BlockerCodes $facts | Should -Be @('firewall_group_incomplete')
        # A name with other padding or case is the same name.
        $facts = Read-Fixture 'snv'
        @($facts.firewall_standard.group_rules)[0].display_name = ' DSTACK Dante LEG: tcp in '
        Get-BlockerCodes $facts | Should -HaveCount 0
    }

    It 'names the UDP out rule an 11-rule group misses (issue 401)' {
        $facts = Read-Fixture 'snv'
        $facts.firewall_standard.group_rules = @($facts.firewall_standard.group_rules | Where-Object { $_.display_name -ne 'dstack Dante leg: UDP out' })
        $blockers = @(Get-ProdPcBlockers -Facts $facts)
        @($blockers | ForEach-Object { $_.Code }) | Should -Be @('firewall_group_incomplete')
        $blockers[0].Text | Should -Match 'holds 11 rule\(s\), 11 of them enabled Block: .*its 12, all enabled Block; missing: dstack Dante leg: UDP out$'
    }

    It 'names a rule of the group dstack''s set does not hold (issue 401)' {
        $facts = Read-Fixture 'snv'
        $extra = [pscustomobject]@{ name = '{x}'; display_name = 'dstack Dante leg: UDP out, test'; group = 'dstack Dante leg'; enabled = $true; action = 'Block'; interface_alias = @('Dante70'); programs = @('Any') }
        $facts.firewall_standard.group_rules = @($facts.firewall_standard.group_rules) + @($extra)
        $blockers = @(Get-ProdPcBlockers -Facts $facts)
        @($blockers | ForEach-Object { $_.Code }) | Should -Be @('firewall_group_incomplete')
        $blockers[0].Text | Should -Match "its 12, all enabled Block; not dstack's: dstack Dante leg: UDP out, test$"
    }

    It 'never plans a firewall action, whatever the state' {
        $mixed = Read-Fixture 'snv'
        $mixed.firewall.Public = $false
        foreach ($facts in @((Read-Fixture 'pp'), (Read-Fixture 'snv'), (Read-Fixture 'fresh'), (Get-PlainOnFacts), $mixed)) {
            @(Get-PlanLines $facts | Where-Object { $_ -like 'firewall *' }) | Should -HaveCount 0
        }
    }

    It 'holds every profile off whatever its rules (PP; no firewall_standard needed)' {
        Get-BlockerCodes (Read-Fixture 'pp') | Should -HaveCount 0
        $facts = Read-Fixture 'snv'
        foreach ($p in @('Domain', 'Private', 'Public')) { $facts.firewall.$p = $false }
        $facts.firewall_standard.group_rules = @()
        Get-BlockerCodes $facts | Should -HaveCount 0
    }

    # Issue 340: PP ran a Dante leg with every profile off from 18.11.2026
    # and read clean. With a leg (the facts' dante_leg: the adapter Dante70)
    # that state is a blocker of its own, whatever the rules and the default
    # actions read; with no leg it holds as before. Nothing is ever planned.
    It 'blocks every profile off on a PC with a Dante leg, and only there (issue 340)' {
        $facts = Read-Fixture 'pp-dante-firewall-off'
        foreach ($read in @($facts, (Copy-Facts $facts))) {
            Test-ProdPcDanteLeg $read | Should -BeTrue
            @(Get-ProdPcPlan -Facts $read) | Should -HaveCount 0
            $blockers = @(Get-ProdPcBlockers -Facts $read)
            @($blockers | ForEach-Object { $_.Code }) | Should -Be @('firewall_off_with_dante_leg')
            $blockers[0].Text | Should -BeExactly "brana firewall je vypnuta a siet Dante (Dante70) nie je filtrovana - every profile is off on a PC with a Dante leg, so the rules of dstack's group filter nothing: switch the firewall on to dstack's standard (every profile on, default Allow in and out, the group dstack Dante leg); this script never switches the firewall"
        }
        # Whatever the active store reads besides the profiles.
        $bare = Read-Fixture 'pp-dante-firewall-off'
        $bare.PSObject.Properties.Remove('firewall_standard')
        Get-BlockerCodes $bare | Should -Be @('firewall_off_with_dante_leg')
        $empty = Read-Fixture 'pp-dante-firewall-off'
        $empty.firewall_standard.group_rules = @()
        $empty.firewall_standard.block_rules = @()
        foreach ($p in @('Domain', 'Private', 'Public')) { $empty.firewall_standard.defaults.$p.inbound = 'Block' }
        Get-BlockerCodes $empty | Should -Be @('firewall_off_with_dante_leg')
        # No leg (no Dante70, or facts of an older capture): off holds.
        $noLeg = Read-Fixture 'pp-dante-firewall-off'
        $noLeg.dante_leg = $false
        Get-BlockerCodes $noLeg | Should -HaveCount 0
        $older = Read-Fixture 'pp-dante-firewall-off'
        $older.PSObject.Properties.Remove('dante_leg')
        Get-BlockerCodes $older | Should -HaveCount 0
    }

    It 'holds a Dante leg on dstack''s standard, and names a profile off by the standard''s own code (issue 340)' {
        # PP as it was set on 19.11.2026: the same facts, every profile on.
        $facts = Read-Fixture 'pp-dante-firewall-off'
        foreach ($p in @('Domain', 'Private', 'Public')) { $facts.firewall.$p = $true }
        Get-BlockerCodes $facts | Should -HaveCount 0
        # Partly on: the existing verdicts, never the new one.
        $facts.firewall.Public = $false
        Get-BlockerCodes $facts | Should -Be @('firewall_off:public')
        $plain = Get-PlainOnFacts
        $plain | Add-Member -NotePropertyName dante_leg -NotePropertyValue $true -Force
        $plain.firewall.Domain = $false
        Get-BlockerCodes $plain | Should -Be @('firewall_on:private', 'firewall_on:public')
        # SNV (its fixture is older than the dante_leg fact) with the leg named.
        $snv = Read-Fixture 'snv'
        $snv | Add-Member -NotePropertyName dante_leg -NotePropertyValue $true -Force
        Get-BlockerCodes $snv | Should -HaveCount 0
    }

    It 'blocks a firewall that is on and follows nothing of the standard, never turning it off' {
        $facts = Get-PlainOnFacts
        Get-BlockerCodes $facts | Should -Be @('firewall_on:domain', 'firewall_on:private', 'firewall_on:public')
        @(Get-ProdPcBlockers -Facts $facts)[0].Text | Should -Match 'never turns a profile off'
        $facts.firewall.Domain = $false
        $facts.firewall.Private = $false
        # An OFF profile's Allow defaults are no attempt at the standard.
        $facts.firewall_standard.defaults.Domain.inbound = 'Allow'
        Get-BlockerCodes $facts | Should -Be @('firewall_on:public')
    }

    It 'blocks a profile that is on when its rules were not read' {
        $facts = Read-Fixture 'pp'
        $facts.firewall.Private = $true
        Get-BlockerCodes $facts | Should -Be @('unreadable:firewall_rules')
    }

    It 'blocks an unread profile and judges nothing else' {
        $facts = Read-Fixture 'snv'
        $facts.firewall.Private = 'NotConfigured'
        $facts.firewall_standard.group_rules = @()
        $blockers = @(Get-ProdPcBlockers -Facts $facts)
        @($blockers | ForEach-Object { $_.Code }) | Should -Be @('unreadable:firewall:private')
        $blockers[0].Text | Should -Match 'reads NotConfigured'
    }

    It "blocks a profile that is off while dstack's standard is set up" {
        $facts = Read-Fixture 'snv'
        $facts.firewall.Public = $false
        Get-BlockerCodes $facts | Should -Be @('firewall_off:public')
    }

    It 'blocks a default action that is not Allow, naming both' {
        $facts = Read-Fixture 'snv'
        $facts.firewall_standard.defaults.Private.outbound = 'Block'
        $blockers = @(Get-ProdPcBlockers -Facts $facts)
        @($blockers | ForEach-Object { $_.Code }) | Should -Be @('firewall_default_block:private')
        $blockers[0].Text | Should -Match 'inbound Allow, outbound Block'
        # Group rules alone are an attempt: Windows' defaults then block.
        $facts = Read-Fixture 'snv'
        foreach ($p in @('Domain', 'Private', 'Public')) { $facts.firewall_standard.defaults.$p.inbound = 'Block' }
        Get-BlockerCodes $facts | Should -Be @('firewall_default_block:domain', 'firewall_default_block:private', 'firewall_default_block:public')
    }

    It 'blocks an enabled Block rule outside the group, by its display name else its name' {
        $facts = Read-Fixture 'snv'
        $facts.firewall_standard.block_rules = @($facts.firewall_standard.block_rules) + @(
            [pscustomobject]@{ name = '{1}'; display_name = 'Block X'; group = ''; display_group = '' },
            [pscustomobject]@{ name = '{2}'; display_name = ''; group = 'Other'; display_group = 'Other' },
            [pscustomobject]@{ name = '{3}'; display_name = 'by display group'; group = ''; display_group = 'dstack Dante leg' }
        )
        $blockers = @(Get-ProdPcBlockers -Facts $facts)
        @($blockers | ForEach-Object { $_.Code }) | Should -Be @('firewall_block_outside_group')
        $blockers[0].Text | Should -Match 'dstack Dante leg\): Block X, \{2\}$'
    }

    It 'reads a leftover rule of the old group dstack155 as a Block rule outside the group (issue 322)' {
        # The per-box group of dstack#155 is no longer accepted: its enabled
        # Block rules are foreign ones, by either group field.
        $facts = Read-Fixture 'snv'
        $facts.firewall_standard.block_rules = @($facts.firewall_standard.block_rules) + @(
            [pscustomobject]@{ name = '{o1}'; display_name = 'dstack155 obs64.exe in'; group = 'dstack155'; display_group = 'dstack155' },
            [pscustomobject]@{ name = '{o2}'; display_name = 'dstack155 TCP out'; group = ''; display_group = 'dstack155' }
        )
        $blockers = @(Get-ProdPcBlockers -Facts $facts)
        @($blockers | ForEach-Object { $_.Code }) | Should -Be @('firewall_block_outside_group')
        $blockers[0].Text | Should -Match 'dstack Dante leg\): dstack155 obs64\.exe in, dstack155 TCP out$'
        # The whole old group and nothing of the new one (a PC never
        # switched): its 14 rules are all outside, and the group is empty.
        $facts = Read-Fixture 'snv'
        $facts.firewall_standard.group_rules = @()
        $facts.firewall_standard.block_rules = @(1..14 | ForEach-Object {
                [pscustomobject]@{ name = "{o$_}"; display_name = "dstack155 rule $_"; group = 'dstack155'; display_group = 'dstack155' }
            })
        Get-BlockerCodes $facts | Should -Be @('firewall_block_outside_group', 'firewall_group_incomplete')
        # Facts an older -SaveFacts wrote with the old group's rules as
        # group rules: read the box again.
        $facts = Read-Fixture 'snv'
        $old = [pscustomobject]@{ name = '{o1}'; display_name = 'dstack155 obs64.exe in'; group = 'dstack155'; enabled = $true; action = 'Block'; interface_alias = @('Dante70'); programs = @('Any') }
        $facts.firewall_standard.group_rules = @($facts.firewall_standard.group_rules) + @($old)
        $blockers = @(Get-ProdPcBlockers -Facts $facts)
        @($blockers | ForEach-Object { $_.Code }) | Should -Be @('unreadable:firewall_rules')
        $blockers[0].Text | Should -Match "no group of dstack's: \{o1\}$"
    }

    It "holds dstack's two rules that keep Arena's NDI off the Dante leg (issue 409)" {
        # resolume-snv since 17.12.2026 18:14 CET, by either group field.
        $group = 'dstack NDI off the Dante leg'
        $names = @(Get-ProdPcNdiRuleNames)
        $names | Should -Be @("${group}: Arena mDNS out", "${group}: Arena mDNS in")
        Get-ProdPcNdiGroup | Should -BeExactly $group
        $facts = Read-Fixture 'snv'
        $facts.firewall_standard.block_rules = @($facts.firewall_standard.block_rules) + @(
            [pscustomobject]@{ name = '{n1}'; display_name = $names[0]; group = $group; display_group = $group },
            [pscustomobject]@{ name = '{n2}'; display_name = $names[1]; group = ''; display_group = ' DSTACK ndi off the Dante LEG ' }
        )
        Get-BlockerCodes $facts | Should -HaveCount 0
        Get-PlanLines $facts | Should -Be @('windows_update ExcludeWUDriversInQualityUpdate')
        Get-BlockerCodes (Copy-Facts $facts) | Should -HaveCount 0
    }

    It "blocks an NDI group that is not exactly dstack's two rules, naming what differs (issue 409)" {
        $group = 'dstack NDI off the Dante leg'
        $names = @(Get-ProdPcNdiRuleNames)
        # One rule of the two.
        $facts = Read-Fixture 'snv'
        $one = [pscustomobject]@{ name = '{n1}'; display_name = $names[0]; group = $group; display_group = $group }
        $facts.firewall_standard.block_rules = @($facts.firewall_standard.block_rules) + @($one)
        $blockers = @(Get-ProdPcBlockers -Facts $facts)
        @($blockers | ForEach-Object { $_.Code }) | Should -Be @('firewall_side_group_incomplete')
        $blockers[0].Text | Should -Match 'missing: dstack NDI off the Dante leg: Arena mDNS in$'
        # Both, and one dstack did not name (no display name: its name).
        $facts = Read-Fixture 'snv'
        $two = [pscustomobject]@{ name = '{n2}'; display_name = $names[1]; group = $group; display_group = $group }
        $other = [pscustomobject]@{ name = '{n3}'; display_name = ''; group = $group; display_group = $group }
        $facts.firewall_standard.block_rules = @($facts.firewall_standard.block_rules) + @($one, $two, $other)
        $blockers = @(Get-ProdPcBlockers -Facts $facts)
        @($blockers | ForEach-Object { $_.Code }) | Should -Be @('firewall_side_group_incomplete')
        $blockers[0].Text | Should -Match "; not dstack's: \{n3\}$"
        # One rule twice: the other is missing, the second is foreign.
        $facts = Read-Fixture 'snv'
        $twice = [pscustomobject]@{ name = '{n4}'; display_name = $names[0]; group = $group; display_group = $group }
        $facts.firewall_standard.block_rules = @($facts.firewall_standard.block_rules) + @($one, $twice)
        $blockers = @(Get-ProdPcBlockers -Facts $facts)
        @($blockers | ForEach-Object { $_.Code }) | Should -Be @('firewall_side_group_incomplete')
        $blockers[0].Text | Should -Match "missing: dstack NDI off the Dante leg: Arena mDNS in; not dstack's: dstack NDI off the Dante leg: Arena mDNS out$"
        # A foreign rule beside both: named alone, the group holds.
        $facts = Read-Fixture 'snv'
        $foreign = [pscustomobject]@{ name = '{x}'; display_name = 'Block X'; group = ''; display_group = '' }
        $facts.firewall_standard.block_rules = @($facts.firewall_standard.block_rules) + @($one, $two, $foreign)
        $blockers = @(Get-ProdPcBlockers -Facts $facts)
        @($blockers | ForEach-Object { $_.Code }) | Should -Be @('firewall_block_outside_group')
        $blockers[0].Text | Should -Match ': Block X$'
    }

    It "holds the mDNS hub's four rules beside the NDI group's two, and none of them (dstack#612)" {
        $hub = 'dstack Dante leg mDNS hub'
        Get-ProdPcHubGroup | Should -BeExactly $hub
        @(Get-ProdPcHubRuleNames) | Should -Be @("${hub}: UDP out to 5353", "${hub}: UDP out from 5353", "${hub}: UDP in to 5353", "${hub}: UDP in from 5353")
        @(Get-ProdPcSideGroups | ForEach-Object { $_.Name }) | Should -Be @('dstack NDI off the Dante leg', $hub)
        $ndi = 'dstack NDI off the Dante leg'
        $facts = Read-Fixture 'snv'
        $i = 0
        $facts.firewall_standard.block_rules = @($facts.firewall_standard.block_rules) + @(
            @(Get-ProdPcNdiRuleNames) | ForEach-Object { [pscustomobject]@{ name = "{n$($i++)}"; display_name = $_; group = $ndi; display_group = $ndi } }
        ) + @(
            @(Get-ProdPcHubRuleNames) | ForEach-Object { [pscustomobject]@{ name = "{h$($i++)}"; display_name = $_; group = ''; display_group = " $($hub.ToUpper()) " } }
        )
        Get-BlockerCodes $facts | Should -HaveCount 0
        Get-BlockerCodes (Copy-Facts $facts) | Should -HaveCount 0
    }

    It "blocks an mDNS hub group that is not all four rules, naming the group and what differs (dstack#612)" {
        $hub = 'dstack Dante leg mDNS hub'
        $names = @(Get-ProdPcHubRuleNames)
        $facts = Read-Fixture 'snv'
        $facts.firewall_standard.block_rules = @($facts.firewall_standard.block_rules) + @(
            $names[0..2] | ForEach-Object { [pscustomobject]@{ name = "{$_}"; display_name = $_; group = $hub; display_group = $hub } }
        )
        $blockers = @(Get-ProdPcBlockers -Facts $facts)
        @($blockers | ForEach-Object { $_.Code }) | Should -Be @('firewall_side_group_incomplete')
        $blockers[0].Text | Should -Match '^the group dstack Dante leg mDNS hub holds 3 enabled Block rule\(s\): dstack wants none or exactly its 4; missing: dstack Dante leg mDNS hub: UDP in from 5353$'
    }

    It 'reads the NDI group alone as no attempt at the standard (issue 409)' {
        $group = 'dstack NDI off the Dante leg'
        $facts = Read-Fixture 'snv'
        $facts.firewall_standard.group_rules = @()
        $facts.firewall_standard.block_rules = @(Get-ProdPcNdiRuleNames | ForEach-Object {
                [pscustomobject]@{ name = "{$_}"; display_name = $_; group = $group; display_group = $group }
            })
        foreach ($name in @('domain', 'private', 'public')) {
            $facts.firewall_standard.defaults.$name.inbound = 'Block'
        }
        Get-BlockerCodes $facts | Should -Be @('firewall_on:domain', 'firewall_on:private', 'firewall_on:public')
    }

    It 'blocks a group rule not bound to the Dante leg alone' {
        $facts = Read-Fixture 'snv'
        $rules = @($facts.firewall_standard.group_rules)
        $rules[0].interface_alias = @('Any')
        $rules[1].interface_alias = @('Dante70', 'Ethernet 4')
        $rules[2].interface_alias = @()
        $blockers = @(Get-ProdPcBlockers -Facts $facts)
        @($blockers | ForEach-Object { $_.Code }) | Should -Be @('firewall_group_interface')
        $blockers[0].Text | Should -Match "\(Dante70\) alone: $([regex]::Escape($rules[0].name)) on Any, $([regex]::Escape($rules[1].name)) on Dante70 \+ Ethernet 4, $([regex]::Escape($rules[2].name)) on no interface$"
    }

    It "holds dstack's generic Dante-leg filter as dante-leg.ps1 creates it (issue 322)" {
        $facts = Read-Fixture 'snv'
        Get-BlockerCodes $facts | Should -HaveCount 0
        Get-PlanLines $facts | Should -Be @('windows_update ExcludeWUDriversInQualityUpdate')
        # The fixture holds exactly the script's list of dstack's names.
        @($facts.firewall_standard.group_rules | ForEach-Object { $_.display_name }) | Should -Be @(Get-ProdPcDanteLegRuleNames)
        @(Get-ProdPcDanteLegRuleNames) | Should -HaveCount 12
        # Through the JSON round trip of a live read.
        Get-BlockerCodes (Copy-Facts $facts) | Should -HaveCount 0
    }

    It 'counts a generic rule by its group or its display group' {
        $facts = Read-Fixture 'snv'
        $rules = @($facts.firewall_standard.block_rules)
        $rules[0].group = ''
        $rules[1].display_group = 'Other'
        $rules[2].group = ' DSTACK DANTE LEG '
        $rules[2].display_group = ''
        Get-BlockerCodes $facts | Should -HaveCount 0
        Test-ProdPcRuleInGroup ([pscustomobject]@{ group = 'dstack Dante'; display_group = 'dstack Dante legs' }) | Should -BeFalse
        Test-ProdPcRuleInGroup ([pscustomobject]@{ group = ''; display_group = 'dstack155' }) | Should -BeFalse
        Test-ProdPcRuleInGroup ([pscustomobject]@{ group = ''; display_group = 'DSTACK dante LEG ' }) | Should -BeTrue
        Get-ProdPcFirewallGroup | Should -BeExactly 'dstack Dante leg'
    }

    It 'blocks a generic group that is not exactly its 12 rules, naming what differs' {
        $facts = Read-Fixture 'snv'
        $facts.firewall_standard.group_rules = @($facts.firewall_standard.group_rules | Select-Object -First 11)
        $blockers = @(Get-ProdPcBlockers -Facts $facts)
        @($blockers | ForEach-Object { $_.Code }) | Should -Be @('firewall_group_incomplete')
        $blockers[0].Text | Should -Match 'dstack Dante leg holds 11 rule\(s\), 11 of them enabled Block: .*its 12, all enabled Block; missing: dstack Dante leg: mDNSResponder\.exe \(x86\) UDP outbound$'
        # A rule disabled, or not a Block rule.
        $facts = Read-Fixture 'snv'
        @($facts.firewall_standard.group_rules)[3].enabled = $false
        @(Get-ProdPcBlockers -Facts $facts)[0].Text | Should -Match 'holds 12 rule\(s\), 11 of them enabled Block'
        $facts = Read-Fixture 'snv'
        @($facts.firewall_standard.group_rules)[7].action = 'Allow'
        Get-BlockerCodes $facts | Should -Be @('firewall_group_incomplete')
        # Twelve rules, one of them not dstack's (another version's name).
        $facts = Read-Fixture 'snv'
        @($facts.firewall_standard.group_rules)[0].display_name = 'dstack Dante leg: TCP'
        $blockers = @(Get-ProdPcBlockers -Facts $facts)
        @($blockers | ForEach-Object { $_.Code }) | Should -Be @('firewall_group_incomplete')
        $blockers[0].Text | Should -Match "missing: dstack Dante leg: TCP in; not dstack's: dstack Dante leg: TCP$"
        # Thirteen: one too many.
        $facts = Read-Fixture 'snv'
        $extra = [pscustomobject]@{ name = '{x}'; display_name = 'dstack Dante leg: TCP in'; group = 'dstack Dante leg'; enabled = $true; action = 'Block'; interface_alias = @('Dante70'); programs = @('Any') }
        $facts.firewall_standard.group_rules = @($facts.firewall_standard.group_rules) + @($extra)
        Get-BlockerCodes $facts | Should -Be @('firewall_group_incomplete')
        # No rule of the group left and default Allow: still the standard, incomplete.
        $facts = Read-Fixture 'snv'
        $facts.firewall_standard.group_rules = @()
        $facts.firewall_standard.block_rules = @()
        $blockers = @(Get-ProdPcBlockers -Facts $facts)
        @($blockers | ForEach-Object { $_.Code }) | Should -Be @('firewall_group_incomplete')
        $blockers[0].Text | Should -Match 'holds 0 rule\(s\), 0 of them enabled Block'
    }

    It 'blocks a group rule read with no group of dstack''s' {
        $facts = Read-Fixture 'snv'
        @($facts.firewall_standard.group_rules)[2].group = ''
        $blockers = @(Get-ProdPcBlockers -Facts $facts)
        @($blockers | ForEach-Object { $_.Code }) | Should -Be @('unreadable:firewall_rules', 'firewall_group_incomplete')
        $blockers[0].Text | Should -Match "no group of dstack's: $([regex]::Escape(@($facts.firewall_standard.group_rules)[2].name))$"
    }

    It 'blocks a generic rule not bound to the Dante leg alone, or naming SongPlayer.exe' {
        $facts = Read-Fixture 'snv'
        $rules = @($facts.firewall_standard.group_rules)
        $rules[1].interface_alias = @('Ethernet 4')
        $rules[4].programs = @('C:\Program Files\SongPlayer\SongPlayer.exe')
        $blockers = @(Get-ProdPcBlockers -Facts $facts)
        @($blockers | ForEach-Object { $_.Code }) | Should -Be @('firewall_group_interface', 'firewall_group_songplayer')
        $blockers[0].Text | Should -Match "alone: $([regex]::Escape($rules[1].name)) on Ethernet 4$"
    }

    It 'blocks a group rule that names SongPlayer.exe' {
        $facts = Read-Fixture 'snv'
        $rules = @($facts.firewall_standard.group_rules)
        $rules[4].programs = @('C:\Program Files\SongPlayer\songplayer.exe')
        $rules[6].programs = @('SongPlayer.exe.bak')
        $blockers = @(Get-ProdPcBlockers -Facts $facts)
        @($blockers | ForEach-Object { $_.Code }) | Should -Be @('firewall_group_songplayer')
        $blockers[0].Text | Should -Match "Dante device\): $([regex]::Escape($rules[4].name))$"
    }

    It 'blocks a group rule that names MediaPlayer.exe, the app''s exe since issue 361' {
        $facts = Read-Fixture 'snv'
        $rules = @($facts.firewall_standard.group_rules)
        $rules[3].programs = @('C:\Program Files\MediaPlayer\MEDIAPLAYER.EXE')
        $rules[5].programs = @('C:\Program Files\MediaPlayer\MediaPlayer.exe.old')
        $blockers = @(Get-ProdPcBlockers -Facts $facts)
        @($blockers | ForEach-Object { $_.Code }) | Should -Be @('firewall_group_songplayer')
        $blockers[0].Text | Should -Match 'MediaPlayer\.exe or SongPlayer\.exe'
        $blockers[0].Text | Should -Match "Dante device\): $([regex]::Escape($rules[3].name))$"
    }
}

Describe 'NDI: reliable UDP off for senders (issue 416)' {
    BeforeAll {
        # The shape of resolume-snv's file (23.12.2026), the names made up.
        $script:NdiText = '{"ndi":{"adapters":{"allowed":["10.77.9.21"]},"groups":{"send":"Public"},"networks":{"ips":""},"rudp":{"recv":{"enable":false}},"tcp":{"recv":{"enable":true}}}}'
    }

    It 'reads <Expected> from <Text>' -TestCases @(
        @{ Text = ''; Expected = '(none)' }
        @{ Text = '{"ndi":{"rudp":{"recv":{"enable":false}}}}'; Expected = '(none)' }
        @{ Text = '{"ndi":{"rudp":{"send":{"enable":true}}}}'; Expected = $true }
        @{ Text = '{"ndi":{"rudp":{"send":{"enable":false}}}}'; Expected = $false }
    ) {
        param($Text, $Expected)
        Get-ProdPcNdiRudpSend -Text $Text | Should -BeExactly $Expected
    }

    It 'sets the one key and keeps the rest, a list of one entry included' {
        $new = ConvertTo-ProdPcNdiRudpOff -Text $script:NdiText
        Get-ProdPcNdiRudpSend -Text $new | Should -BeExactly $false
        $config = $new | ConvertFrom-Json
        $config.ndi.rudp.PSObject.Properties.Remove('send')
        ConvertTo-Json -InputObject $config -Depth 50 -Compress | Should -BeExactly $script:NdiText
    }

    It 'turns a stored true off, and makes the file of a PC that has none' {
        Get-ProdPcNdiRudpSend -Text (ConvertTo-ProdPcNdiRudpOff -Text '{"ndi":{"rudp":{"send":{"enable":true}}}}') | Should -BeExactly $false
        ConvertTo-Json -InputObject ((ConvertTo-ProdPcNdiRudpOff -Text '') | ConvertFrom-Json) -Depth 9 -Compress | Should -BeExactly '{"ndi":{"rudp":{"send":{"enable":false}}}}'
    }

    It 'plans one change until it is off, then none' {
        foreach ($current in @('(none)', $true)) {
            $facts = Read-Fixture 'snv'
            $before = @(Get-ProdPcPlan -Facts $facts).Count
            $facts | Add-Member -NotePropertyName 'ndi' -NotePropertyValue ([pscustomobject]@{ path = 'C:\ProgramData\NDI\ndi-config.v1.json'; rudp_send = $current })
            $plan = @(Get-ProdPcPlan -Facts $facts)
            $plan.Count | Should -Be ($before + 1)
            $plan[-1].Area | Should -BeExactly 'ndi'
            $plan[-1].Path | Should -BeExactly 'C:\ProgramData\NDI\ndi-config.v1.json'
            Set-FactsAsApplied -Facts $facts -Actions @($plan[-1])
            @(Get-ProdPcPlan -Facts $facts).Count | Should -Be $before
        }
    }

    It 'writes the file whole and keeps the one before it' {
        $path = Join-Path $TestDrive 'NDI/ndi-config.v1.json'
        Set-ProdPcNdiRudpOff -Path $path
        Get-ProdPcNdiRudpSend -Text ([IO.File]::ReadAllText($path)) | Should -BeExactly $false
        [IO.File]::WriteAllText($path, $script:NdiText)
        Set-ProdPcNdiRudpOff -Path $path
        Get-ProdPcNdiRudpSend -Text ([IO.File]::ReadAllText($path)) | Should -BeExactly $false
        [IO.File]::ReadAllText((Join-Path $TestDrive 'NDI/ndi-config.v1.before-setup.json')) | Should -BeExactly $script:NdiText
        Test-Path -LiteralPath "$path.new" | Should -BeFalse
    }

    It 'keeps the first file as the backup when it is turned off a second time' {
        $path = Join-Path $TestDrive 'NDI2/ndi-config.v1.json'
        New-Item -ItemType Directory -Force -Path (Split-Path -Parent $path) | Out-Null
        [IO.File]::WriteAllText($path, $script:NdiText)
        Set-ProdPcNdiRudpOff -Path $path
        [IO.File]::WriteAllText($path, '{"ndi":{"rudp":{"send":{"enable":true}}}}')
        Set-ProdPcNdiRudpOff -Path $path
        Get-ProdPcNdiRudpSend -Text ([IO.File]::ReadAllText($path)) | Should -BeExactly $false
        [IO.File]::ReadAllText((Join-Path $TestDrive 'NDI2/ndi-config.v1.before-setup.json')) | Should -BeExactly $script:NdiText
    }

    It 'never repeats the text of a file it cannot parse' {
        foreach ($call in @({ Get-ProdPcNdiRudpSend -Text 'blob-1234 {' }, { ConvertTo-ProdPcNdiRudpOff -Text 'blob-1234 {' })) {
            $message = ''
            try { & $call | Out-Null } catch { $message = $_.Exception.Message }
            $message | Should -BeExactly "NDI's settings file is not valid JSON (11 characters)"
        }
    }

    It 'reads a file it cannot parse as unreadable, and that blocks NDI alone' {
        $programData = $env:ProgramData
        try {
            $env:ProgramData = Join-Path $TestDrive 'broken'
            New-Item -ItemType Directory -Force -Path (Join-Path $env:ProgramData 'NDI') | Out-Null
            $path = Join-Path $env:ProgramData 'NDI\ndi-config.v1.json'
            [IO.File]::WriteAllText($path, 'blob-1234 {')
            $read = Read-ProdPcNdi
        } finally {
            $env:ProgramData = $programData
        }
        $facts = Read-Fixture 'snv'
        $actions = @(Get-ProdPcPlan -Facts $facts).Count
        $blockers = @(Get-ProdPcBlockers -Facts $facts).Count
        $facts | Add-Member -NotePropertyName 'ndi' -NotePropertyValue (ConvertTo-Json -InputObject $read | ConvertFrom-Json)
        @(Get-ProdPcPlan -Facts $facts).Count | Should -Be $actions
        $now = @(Get-ProdPcBlockers -Facts $facts)
        $now.Count | Should -Be ($blockers + 1)
        $now[-1].Code | Should -BeExactly 'unreadable:ndi'
        $now[-1].Text | Should -Match 'not valid JSON'
        $now[-1].Text | Should -Not -Match 'blob'
    }
}

Describe 'The notebook''s Intel audio DSP (issue 432)' {
    BeforeAll {
        # resolume-pp's, read on 28.12.2026 (the instance id's tail made up).
        $script:DspId = 'PCI\VEN_8086&DEV_51C8&SUBSYS_380E17AA&REV_01\3&0&0&FB'
        function New-DspFacts {
            param($Enabled)
            $facts = Read-Fixture 'pp'
            $facts | Add-Member -NotePropertyName 'audio_dsp' -NotePropertyValue @([pscustomobject]@{ name = 'Intel Smart Sound Technology BUS'; instance_id = $script:DspId; enabled = $Enabled })
            return $facts
        }
    }

    It 'plans to disable it, last, until it is disabled' {
        $before = @(Get-ProdPcPlan -Facts (Read-Fixture 'pp')).Count
        $facts = New-DspFacts $true
        $plan = @(Get-ProdPcPlan -Facts $facts)
        $plan.Count | Should -Be ($before + 1)
        $plan[-1].Area | Should -BeExactly 'audio'
        $plan[-1].Kind | Should -BeExactly 'pnp_disable'
        $plan[-1].InstanceId | Should -BeExactly $script:DspId
        Set-FactsAsApplied -Facts $facts -Actions @($plan[-1])
        @(Get-ProdPcPlan -Facts $facts).Count | Should -Be $before
    }

    It 'plans nothing on a PC with none' {
        $facts = Read-Fixture 'snv'
        $before = @(Get-ProdPcPlan -Facts $facts).Count
        $facts | Add-Member -NotePropertyName 'audio_dsp' -NotePropertyValue @()
        @(Get-ProdPcPlan -Facts $facts).Count | Should -Be $before
    }

    It 'reads only the DSP''s bus, and problem 22 as disabled' {
        function Get-PnpDevice {
            [pscustomobject]@{ FriendlyName = 'Speakers'; Service = 'IntcAzAudAddService'; Problem = 0; InstanceId = 'A' }
            [pscustomobject]@{ FriendlyName = 'BUS'; Service = 'IntcAudioBus'; Problem = 0; InstanceId = 'B' }
            [pscustomobject]@{ FriendlyName = 'BUS'; Service = 'IntcAudioBus'; Problem = 22; InstanceId = 'C' }
        }
        $read = @(Read-ProdPcAudioDsp)
        @($read | ForEach-Object { $_.instance_id }) | Should -Be @('B', 'C')
        @($read | ForEach-Object { $_.enabled }) | Should -Be @($true, $false)
    }

    It 'disables exactly that device' {
        $script:Disabled = @()
        function Disable-PnpDevice { param([string]$InstanceId, [switch]$Confirm) $script:Disabled += $InstanceId }
        Invoke-ProdPcAction -Action @(Get-ProdPcPlan -Facts (New-DspFacts $true))[-1]
        $script:Disabled | Should -Be @($script:DspId)
    }
}

Describe 'setup-prod-pc.ps1 itself' {
    It 'plans from a facts file and changes nothing (-Plan -FactsJson), exit 0' {
        $output = & $script:Pwsh -NoProfile -NonInteractive -File $script:ScriptPath -Plan -FactsJson (Join-Path $script:FixtureDir 'snv.json') -NicStandard $script:NicStandardPath 2>&1
        $LASTEXITCODE | Should -Be 0
        $text = ($output | ForEach-Object { "$_" }) -join "`n"
        $text | Should -Match 'PLAN  windows_update ExcludeWUDriversInQualityUpdate: \(none\) -> 1  \['
        $text | Should -Match 'plan: 1 change\(s\), 0 blocker\(s\); nothing was changed'
    }

    It "says there is nothing to change on PP" {
        $output = & $script:Pwsh -NoProfile -NonInteractive -File $script:ScriptPath -Plan -FactsJson (Join-Path $script:FixtureDir 'pp.json') -NicStandard $script:NicStandardPath 2>&1
        $LASTEXITCODE | Should -Be 0
        (($output | ForEach-Object { "$_" }) -join "`n") | Should -Match 'nothing to change'
    }

    It 'prints every fresh action and still exits 0 in -Plan' {
        $output = & $script:Pwsh -NoProfile -NonInteractive -File $script:ScriptPath -Plan -FactsJson (Join-Path $script:FixtureDir 'fresh.json') -NicStandard $script:NicStandardPath 2>&1
        $LASTEXITCODE | Should -Be 0
        @($output | Where-Object { "$_" -like 'PLAN  *' }) | Should -HaveCount 26
        (($output | ForEach-Object { "$_" }) -join "`n") | Should -Match "PLAN  soundgrid_nic adapter 'Ethernet' \*FlowControl: 3 -> 0"
    }

    It 'names the driver blocker in -Plan and still exits 0 (issue 337)' {
        $output = & $script:Pwsh -NoProfile -NonInteractive -File $script:ScriptPath -Plan -FactsJson (Join-Path $script:FixtureDir 'pp-dante-old-driver.json') -NicStandard $script:NicStandardPath 2>&1
        $LASTEXITCODE | Should -Be 0
        $text = ($output | ForEach-Object { "$_" }) -join "`n"
        $text | Should -Match "BLOCKED dante_nic_driver_old: sietova karta 'Ethernet 4' nesie Dante a jej ovladac nie je podla standardu sietovych kariet \(dstack\): neponuka PendingTransmits, TransmitBufferLen - "
        # Issue 340: that fixture's firewall is off with the leg.
        $text | Should -Match 'plan: 0 change\(s\), 2 blocker\(s\)'
        $text | Should -Not -Match 'PLAN  nic'
    }

    It 'names the Dante leg with the firewall off in -Plan and still exits 0 (issue 340)' {
        $output = & $script:Pwsh -NoProfile -NonInteractive -File $script:ScriptPath -Plan -FactsJson (Join-Path $script:FixtureDir 'pp-dante-firewall-off.json') -NicStandard $script:NicStandardPath 2>&1
        $LASTEXITCODE | Should -Be 0
        $text = ($output | ForEach-Object { "$_" }) -join "`n"
        $text | Should -Match 'BLOCKED firewall_off_with_dante_leg: brana firewall je vypnuta a siet Dante \(Dante70\) nie je filtrovana'
        $text | Should -Match 'plan: 0 change\(s\), 1 blocker\(s\)'
        $text | Should -Not -Match 'PLAN  firewall'
    }

    It "names each firewall blocker in -Plan and still exits 0 (issue 255)" {
        $facts = Read-Fixture 'snv'
        $facts.firewall.Public = $false
        $path = Join-Path ([System.IO.Path]::GetTempPath()) "setup-prod-pc-fw-$PID.json"
        try {
            ConvertTo-Json -InputObject $facts -Depth 20 | Set-Content -LiteralPath $path -Encoding UTF8
            $output = & $script:Pwsh -NoProfile -NonInteractive -File $script:ScriptPath -Plan -FactsJson $path -NicStandard $script:NicStandardPath 2>&1
            $LASTEXITCODE | Should -Be 0
            $text = ($output | ForEach-Object { "$_" }) -join "`n"
            $text | Should -Match 'BLOCKED firewall_off:public: '
            $text | Should -Not -Match 'PLAN  firewall'
        } finally {
            Remove-Item -LiteralPath $path -ErrorAction SilentlyContinue
        }
    }

    It 'refuses -FactsJson without the NIC standard''s file (it never fetches for a fixture), exit 2' {
        $output = & $script:Pwsh -NoProfile -NonInteractive -File $script:ScriptPath -Plan -FactsJson (Join-Path $script:FixtureDir 'snv.json') 2>&1
        $LASTEXITCODE | Should -Be 2
        (($output | ForEach-Object { "$_" }) -join "`n") | Should -Match '-FactsJson needs -NicStandard'
    }

    It 'names the standard it judged by' {
        $output = & $script:Pwsh -NoProfile -NonInteractive -File $script:ScriptPath -Plan -FactsJson (Join-Path $script:FixtureDir 'pp.json') -NicStandard $script:NicStandardPath 2>&1
        $LASTEXITCODE | Should -Be 0
        $version = (Get-Content -Raw -LiteralPath $script:NicStandardPath | ConvertFrom-Json).version
        (($output | ForEach-Object { "$_" }) -join "`n") | Should -Match "dstack's NIC standard version $version from "
    }

    It 'refuses -FactsJson without -Plan (a fixture is never applied), exit 2' {
        $output = & $script:Pwsh -NoProfile -NonInteractive -File $script:ScriptPath -FactsJson (Join-Path $script:FixtureDir 'snv.json') 2>&1
        $LASTEXITCODE | Should -Be 2
        (($output | ForEach-Object { "$_" }) -join "`n") | Should -Match 'add -Plan'
    }

    It 'refuses to read a PC that is no Windows, exit 3' {
        $output = & $script:Pwsh -NoProfile -NonInteractive -File $script:ScriptPath -Plan 2>&1
        $LASTEXITCODE | Should -Be 3
        (($output | ForEach-Object { "$_" }) -join "`n") | Should -Match 'no Windows PC'
    }

    It 'saves the facts it planned from (-SaveFacts) in the shape it reads' {
        $saved = Join-Path ([System.IO.Path]::GetTempPath()) "setup-prod-pc-facts-$PID.json"
        try {
            & $script:Pwsh -NoProfile -NonInteractive -File $script:ScriptPath -Plan -FactsJson (Join-Path $script:FixtureDir 'fresh.json') -NicStandard $script:NicStandardPath -SaveFacts $saved | Out-Null
            $LASTEXITCODE | Should -Be 0
            $again = Get-Content -Raw -LiteralPath $saved | ConvertFrom-Json
            # The standard is never part of the captured facts.
            @($again.PSObject.Properties | ForEach-Object { $_.Name }) | Should -Not -Contain 'nic_standard'
            Get-PlanLines (Add-ProdPcFactsStandard -Facts $again -Standard $script:NicStandard) | Should -Be (Get-PlanLines (Read-Fixture 'fresh'))
        } finally {
            Remove-Item -LiteralPath $saved -ErrorAction SilentlyContinue
        }
    }

    It 'is ASCII (Windows PowerShell 5.1 reads it as cp1252) and names its irm line' {
        $bytes = [System.IO.File]::ReadAllBytes($script:ScriptPath)
        @($bytes | Where-Object { $_ -gt 127 }) | Should -HaveCount 0
        $text = [System.IO.File]::ReadAllText($script:ScriptPath)
        $text | Should -Match ([regex]::Escape('irm https://raw.githubusercontent.com/zbynekdrlik/songplayer/main/scripts/setup-prod-pc.ps1 | iex'))
        $text | Should -Match ([regex]::Escape("`$ErrorActionPreference = 'Stop'"))
        $text | Should -Match 'Set-StrictMode -Version Latest'
    }
}
