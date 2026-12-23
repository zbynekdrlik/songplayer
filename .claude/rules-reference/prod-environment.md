# Full text of `.claude/rules/prod-environment.md` (kept by `airuleset.py rules-split`)

# The production environment (#233): LTSC or Windows 11 IoT Enterprise, Defender / antivirus OFF, the firewall off or dstack's standard (#255); the audio profile (#255)

## Why

PP's Waves SoundGrid output popped (LV1 counted errors) on every child
process SongPlayer launched (the 10-min sync's yt-dlp, `/youtube/probe`).
Proven on PP, 11.10.2026 (the last comments of #233):

- an xperf kernel trace: the driver's resync came ~60 ms after SongPlayer
  created yt-dlp; the audio thread's DPC wake-ups turned irregular
  (16.5 ms instead of 10.7) on CPUs busy with **MsMpEng.exe**;
- A/B/A on `/youtube/probe`: as is +2…+3 resyncs per probe; a Defender
  `ExclusionProcess` for yt-dlp + deno 0, 0, 0, 0; exclusion removed
  +2…+3 again. Every earlier hypothesis (handle inheritance, console,
  priority, CPU, network, the driver sharing SongPlayer's process) was
  ruled out by measurement;
- with Defender's real-time protection off on PP: 4 probes, 0 resyncs, 0
  hard re-centres.

**The owner's rule (11.10.2026):** a production PC runs Windows LTSC, with
Defender / antivirus / firewall OFF, and "nemôže nič len tak zasahovať do
production-grade PC/SW": no startup check and no E2E test may let a box run
otherwise. **Ruling of the same night:** Windows 11 IoT Enterprise
(`EditionID` `IoTEnterprise`, not LTSC: SNV) is allowed too. No allowance
(env var, skip) exists in the gate. **Superseded for the firewall (#255, dstack#155,
10.11.2026):** a PC with a Dante leg keeps its firewall ON by dstack's
two-network standard (below, "The firewall's rule"). The review of 12.10.2026 (5🟡 7🔵, all
fixed) closed the gaps listed under "Review 12.10.2026" below.

## The check (pure: `prod_env.rs` the verdict, `prod_env_read.rs` the facts; glue: `prod_env_win.rs`)

The glue only READS raw values; every decision is pure and Linux-tested.
Nothing spawns a process (a launched process is what Defender scanned):
registry through `RegGetValueW` and the service manager through
`OpenSCManagerW` / `QueryServiceStatusEx` (windows-sys `Win32_System_Registry`,
`Win32_System_Services`), WMI through the `windows` 0.58 crate
(`Win32_System_{Com,Rpc,Wmi}`). Never PowerShell, `wmic` or any other
process for this.

- **Two reads per check** (`Platform`, `next_check`):
  - `read_direct` (`DirectRead`), at each check, never bounded: the
    edition, product name and build (`HKLM\SOFTWARE\Microsoft\Windows
    NT\CurrentVersion` `EditionID`, `ProductName`, `CurrentBuildNumber`),
    the firewall's registry values (below), the `WinDefend` service's state;
  - `read_wmi` (`WmiRead`), behind the bounded `Reader<T>` (`READ_BOUND`
    30 s), on a thread of its own (COM MTA, never the blocking pool's
    apartment): Defender's status row, the firewall's active store, the
    Security Center's antivirus products. Every `ConnectServer` passes
    `WBEM_FLAG_CONNECT_USE_MAX_WAIT` (it gives up after 2 min instead of
    never), each proxy and enumerator is set to impersonate with
    `CoSetProxyBlanket` (never `CoInitializeSecurity`: it is
    process-wide), `Next` waits 10 s per row (`WBEM_S_TIMEDOUT` = an
    error), at most 64 rows.
  - A WMI read past the bound is unreadable and the NEXT check waits for
    that same read again (never a second thread); a read that FINISHED
    only after its call gave up is stale (up to a period old) and is
    dropped: the next call reads afresh. A WMI hang leaves every registry
    fact (and the firewall's registry fallback) fresh.
- **Edition** (`edition_allowed`): `LTSC_EDITIONS` (`EnterpriseS`,
  `EnterpriseSN`, `IoTEnterpriseS`, `IoTEnterpriseSK`) at any build;
  `IOT_ENTERPRISE_EDITIONS` (`IoTEnterprise`, `IoTEnterpriseK`, the
  subscription edition) only from `WINDOWS_11_BUILD` 22000 (the owner
  allowed "11 IoT Enterprise"); ASCII case ignored, trimmed. Anything else
  (`Enterprise`, `Professional`, `Core`, the evaluation `EnterpriseSEval`)
  is `edition_not_allowed`, naming the edition and the build. An IoT
  Enterprise edition whose build was not read is `unreadable:build`.
- **Firewall**, per profile (domain, private, public): its row in the
  ACTIVE policy store (`root\StandardCimv2` `MSFT_NetFirewallProfile` read
  with the `IWbemContext` value `PolicyStore = "ActiveStore"`: the local
  settings merged with every group policy), `Enabled` 0 off / 1 on
  (`active_firewall`); any other value (2 = not configured), no row or no
  value is no answer. Only then does the registry decide
  (`firewall_from_registry`), and `read_errors` says so ("…: the registry
  decided"): the group-policy value
  `HKLM\SOFTWARE\Policies\Microsoft\WindowsFirewall\<Domain|Private|Public>Profile\EnableFirewall`
  and, for the private and public profiles, the older
  Administrative-Templates policy `…\WindowsFirewall\StandardProfile\EnableFirewall`
  (with either set, ANY set policy saying on reads on: a fallback never
  passes a box a policy turns on), else the local
  `HKLM\SYSTEM\CurrentControlSet\Services\SharedAccess\Parameters\FirewallPolicy\<Domain|Standard|Public>Profile\EnableFirewall`.
- **The firewall's rule follows dstack's two-network standard** (#255, the
  owner's ruling on dstack#155, 10.11.2026, after the trial 10:51–11:51Z;
  dstack `docs/two-networks.md` §3; design comment on #255 "Design: the
  firewall rule follows dstack's two-network standard"). It REPLACES #233's
  "every profile off" (the firewall was part of #233's profile, never
  separately proven: the pops were Defender's scan). Two states hold
  (`sp_core::prod_env::firewall`, `FirewallMode` on the status's
  `firewall.mode`):
  - `off`: every profile off, accepted only on a PC with no Dante leg
    (#340: with a leg it is the problem `firewall_off_with_dante_leg`, below);
  - `dante_leg` (#322, dstack#264, the owner's decision of 13.11.2026: one
    identical Dante-leg filter on every PC): every profile on, each
    profile's `DefaultInboundAction` and `DefaultOutboundAction` Allow (2;
    4 Block, 0 not configured), every ENABLED Block rule in one of dstack's
    side groups (#409, below) or in the group `dstack Dante leg`
    (`DANTE_LEG_GROUP`), whose rules are, BY NAME,
    exactly one set of `DANTE_LEG_RULE_SETS` (#401, dstack#616): the 12 of
    dstack v0.6.295+ (`DANTE_LEG_RULE_NAMES`, the script's order) or the 10
    made before it (`DANTE_LEG_RULE_NAMES_BEFORE_0_6_295`: resolume-snv
    since 13.11.2026, resolume-pp since 18.11.2026; both read 19.11.2026:
    10 in the group, none outside; SNV still 10 on 16.12.2026). The older
    set is accepted only until dstack re-applies its v0.6.295+ script on
    every PC; then it is deleted (from sp-core and the setup script).
    A name matches with padding and ASCII case ignored; a second rule of
    one name is an extra. dstack (never SongPlayer) re-applies its script;
    we make no firewall rule.
    dstack's `tools/windows/dante-leg.ps1` (read at tag v0.6.123, recorded on
    #322 comment 6860319670; v0.6.298's `Get-DanteLegRules` read for #401)
    creates them, each `-Action Block -Enabled True
    -Profile Any -InterfaceAlias <Dante adapter>`: `TCP in` / `TCP out`
    (every port but 22 and 8092), `UDP in` (all but Dante's ports, the flow
    range 29800-31847 and the ephemeral ports, off Dante's groups), `UDP
    in, ephemeral ports` (49152-65535 from any remote port but 5353),
    since v0.6.295 `UDP out` (every local and remote port but Dante's) and
    `UDP out, from Dante's ports` (Dante's local ports to any remote port
    but Dante's and the askers' 32768-65535; dstack#609's allow list), and
    UDP in + out of `svchost.exe`, `mDNSResponder.exe` and
    `mDNSResponder.exe (x86)`; display names `dstack Dante leg: <what>`
    (`DANTE_LEG_RULE_NAMES`). `dante-leg.ps1 -InterfaceAlias <adapter>`
    installs it; `-Mode check -InterfaceAlias <adapter>` is dstack's own
    verdict (exit 0, else one `ERROR` line per problem).
  - **dstack's side groups** (#409; `SIDE_GROUPS` in sp-core, each a
    `SideGroup {name, rules}`, the script's `Get-ProdPcSideGroups`): groups
    dstack installs with their own `dante-leg.ps1` modes, so
    `dstack Dante leg` keeps exactly its set. Each holds 0 rules or exactly
    ALL of its rules, each once, by display name (padding and case
    ignored); anything else is `firewall_side_group_incomplete` naming the
    group, `missing` and `unexpected`, in the server and in the setup
    script, so a rule dstack did not name never passes. Once an attempt is
    under way they are judged; none is an attempt itself, and their rules
    are never counted in `dante_leg_group_rules`.
    - `dstack NDI off the Dante leg` (`NDI_OFF_LEG`, dstack#609, 17.12.2026):
      Arena.exe's mDNS (UDP 5353) blocked on the Dante adapter, `…: Arena
      mDNS out` / `…: Arena mDNS in`; resolume-snv and songs-snv hold it.
      Why: the NDI SDK announces on every adapter, a receiver can pick the
      Dante address, where the leg's filter blocks NDI's TCP.
    - `dstack Dante leg mDNS hub` (`MDNS_HUB`, dstack#612, v0.6.308
      `-Mode mdns-hub`): UDP 5353 on the Dante adapter left to `dmdns` and
      DanteDiscovery alone (out to / out from / in to / in from 5353), so
      no other program's mDNS (SongPlayer's NDI, #357) reaches the Dante
      VLAN. dstack installs it on a PC only after SongPlayer accepting it
      runs there (asked on #357).
    - A new group or name comes only with a dstack release, its final names
      given on a ticket BEFORE any PC gets it: add it to `SIDE_GROUPS` and
      the script together (a Rust test pins the script's copy). Never
      accept a group by its name alone: an unknown rule in it would pass.
  - **The per-box group of dstack#155 (`dstack155`, exactly 14 rules) is
    no longer accepted** (#322's last item, 19.11.2026: both PCs run the
    generic filter, so the transition's second state, its mode
    `dstack155`, the problem `firewall_groups_mixed` and the status field
    `dstack_group_rules` are deleted, not kept as a fallback). An enabled
    Block rule of that group is a rule OUTSIDE the group, named like any
    foreign Block rule: `firewall_block_outside_group` once the standard
    is attempted (a default Allow or a rule of the generic group); a PC
    that never switched reads that plus `firewall_group_incomplete` (0).
    Old-group rules are no attempt themselves: with Windows' own default
    Block and no generic rule such a PC reads `firewall_on:<p>` alone (a
    failure either way). A DISABLED leftover rule of the old group
    filters nothing: neither check reads it (the script blocked on one as
    `firewall_groups_mixed` during the transition). Tests: `rules_of_the_old_group_are_block_rules_outside_the_group`
    (sp-server), `the_groups_block_rules_are_counted_and_the_rest_named`
    (the reader), Pester "reads a leftover rule of the old group …".
  - Depth of each check: both judge the group by its rule NAMES (#401; the
    in-process one reads its enabled Block rules only, the setup script any
    rule of the group, enabled or not: a disabled one makes it incomplete
    for the script only); neither judges ports / addresses /
    programs — that is dstack's `-Mode check`, not run by SongPlayer or
    the deploy yet.
  - A rule belongs to a group by its `RuleGroup` or `DisplayGroup`
    (`rule_home` → `RuleHome::{DanteLeg, Side(i), Outside}`: trimmed,
    ASCII case ignored).
  - Read in the same WMI pass: the profile row's two default actions
    (`active_defaults`, both or none; the registry fallback has none) and
    `SELECT InstanceID, DisplayName, RuleGroup, DisplayGroup FROM
    MSFT_NetFirewallRule WHERE Action = 4 AND Enabled = 1` with the same
    ActiveStore context (`query_firewall_rules`, `block_rules`: a rule is
    the group's by its `RuleGroup` or `DisplayGroup`, trimmed, ASCII case
    ignored; one outside is named by `DisplayName`, else `InstanceID`). At
    most `MAX_ROWS` = 64 rows come back: more enabled Block rules than that
    read as outside ones / a wrong count, never as the standard.
  - The verdict (`prod_env_firewall.rs::problems`, pure): an unread profile
    = `unreadable:firewall:<p>` and nothing else judged; all off = no
    problem on a PC with no Dante leg, and the ONE problem
    `firewall_off_with_dante_leg` on a PC with one (#340; rules and defaults
    ignored either way); a profile on: the standard is
    ATTEMPTED once the group holds a rule, a profile that is ON allows both
    ways, or the rules are unread. Not attempted = `firewall_on:<p>` for each
    profile on, nothing else (a firewall simply on). Attempted = per profile
    in order `firewall_off:<p>` (off) or, on, `firewall_default_block:<p>`
    (`unreadable:firewall_defaults:<p>` with none read), then
    `firewall_block_outside_group` (names), `firewall_group_incomplete`,
    `firewall_side_group_incomplete` (#409, one per side group), or instead
    of the three
    `unreadable:firewall_rules`. `firewall_group_incomplete` (#401)
    carries `missing` (the names of the closest set no rule has) and
    `unexpected` (the group's rules that set does not hold); the closest set
    is the one with the fewest differences, the current (12) on a tie, so
    11 rules short of `UDP out` name it missing. Slovak: "skupina pravidiel
    „dstack Dante leg“ nemá pravidlá, aké vytvára skript dstack
    dante-leg.ps1; chýbajúce pravidlá: …; pravidlá navyše: …" (each part
    only when not empty). The reader (`block_rules`) collects the group's
    names (`BlockRules.dante_leg: Vec<String>`: `DisplayName`, else
    `InstanceID`); the status's `dante_leg_group_rules` is their count.
    Tests: `prod_env_firewall_tests.rs` (`dstack_v0_6_295s_twelve_rules_hold`,
    `the_ten_rules_before_v0_6_295_still_hold`,
    `an_eleven_rule_group_names_its_missing_udp_out`,
    `an_unknown_rule_in_the_group_is_named`,
    `the_group_holds_exactly_dstacks_rules_by_name`,
    `a_rule_name_matches_with_padding_and_case_ignored`).
  - Items 2's interface binding (`Dante70`) and 4 (no rule names
    the app's exe, MediaPlayer.exe or SongPlayer.exe, #361) are read by the setup script only (the filter classes
    are separate WMI associations; the cmdlets read them directly).
- **Defender**: `root\Microsoft\Windows\Defender` `MSFT_MpComputerStatus`
  `RealTimeProtectionEnabled`, `AMRunningMode`, `AntivirusEnabled`
  (`defender_realtime`, `PASSIVE_MODES`):
  - real-time on = `defender_realtime_on`;
  - #255: `BehaviorMonitorEnabled`, `IoavProtectionEnabled`,
    `OnAccessProtectionEnabled` from the same row
    (`read::defender_protections_on`), each on = one
    `defender_protection_on:<behavior_monitoring|ioav|on_access>` after
    real-time; a row with no value is `unreadable:defender`, not installed
    or the service stopped = none; `defender_protections_on` on the status,
    the post-deploy gate wants `[]`. Why: on resolume-snv a
    security-intelligence update (7.11.2026 16:33Z, event 5007 to
    `Default`) turned behaviour monitoring, IOAV and script scanning back
    on while real-time stayed off, and the check read ok for 25 h. Script
    scanning has no status property: only the setup script sets it. The
    Windows CI job does not compare these three with `Get-MpComputerStatus`
    yet;
  - a mode that still scans files while another product leads ("Passive
    Mode", "Passive", "EDR Block Mode", "SxS Passive Mode", Microsoft's
    `Get-MpComputerStatus` doc) = `defender_passive_mode`, even with
    real-time off; `Normal` / `Not running` are fine;
  - `AntivirusEnabled` and the mode are shown only;
  - `WBEM_E_INVALID_NAMESPACE` / `WBEM_E_INVALID_CLASS` = not installed =
    off;
  - its status unreadable (no instance, no value, no mode, an error, the
    WMI read timed out): the `WinDefend` service decides
    (`defender_service_off`): stopped (a disabled service is stopped) or
    `ERROR_SERVICE_DOES_NOT_EXIST` = off; running, starting or unreadable =
    `unreadable:defender`, the read error naming both reasons.
- **Other antivirus products** (`antivirus_on`): `root\SecurityCenter2`
  `AntiVirusProduct` (`displayName`, `instanceGuid`, `productState`).
  Defender's own entry (GUID `DEFENDER_AV_GUID`
  `{D68DDC3A-831F-4fae-9E44-DA132C1ACF46}`, or the names "Windows Defender"
  / "Microsoft Defender Antivirus") is skipped: Defender is checked through
  its own status. Every other product whose `productState` has the
  scanner's on bit (`AV_STATE_ON` 0x1000) is `antivirus_on` (one problem
  per product, named). The word is undocumented but stable since Vista:
  bits 16-23 the provider kind, bits 8-15 the scanner (0x10 on, 0x00 off,
  0x01 snoozed / expired), bits 0-7 the definitions (0x00 up to date, 0x10
  out of date); e.g. 0x061100 Defender on, 0x060100 Defender off, 0x041000
  a product on. A product with no state, or a failed query, is
  `unreadable:antivirus`; no Security Center (a server SKU, the CI runner)
  lists none.
- **Unreadable is a problem**, never fine (`unreadable:<what>`, "… sa
  nepodarilo zistiť"); the why is in `read_errors` (each reason once).

## The audio profile (#255 lane 1: the checks and the gate)

The owner (12.10.2026): what was found and set by hand on PP and SNV is
built into SongPlayer, so a reinstalled or new PC is checked by SongPlayer
itself and the deploy gate, never set up from memory. Lane 1 checks; lane 2
APPLIES: `scripts/setup-prod-pc.ps1` (below, "The setup script") runs
between SongPlayer's stop and its start in every deploy, and alone on a new
PC. SongPlayer itself never changes a system setting, with ONE exception: it
holds the NVIDIA GPU's clocks fixed while video plays (#317,
`video-decode.md`). It is one because it is no setting of the PC: nothing is
stored, the driver forgets the lock at a reboot or a driver reload, and
SongPlayer frees it ten minutes after the last play, at its exit and when its
switch `gpu_clocks_hold` goes off; and the switch is on only where it was
measured (`true` stored on resolume-snv; off by default).

**Files.** Pure: `sp_core::prod_env::audio` (`prod_env_audio.rs`: the
vocabulary, the wire shape, `notes`), sp-server `prod_env::audio`
(`prod_env_audio.rs`: the facts, the verdict, the view) and
`prod_env::audio::read` (`prod_env_audio_read.rs`: the walk). Glue:
`prod_env_audio_win.rs`, read once per check from `read_direct`
(`DirectRead.audio`: registry-fast, so read directly, not behind the WMI
bound); `facts_from` takes it and appends its reasons to `read_errors`
(each once).

**The walk is pure over a registry reader.** `RegistryRead` has two
primitives (a value of any type, a key's subkeys under HKLM); the glue
implements them with `RegGetValueW(RRF_RT_ANY | RRF_NOEXPAND)` (the bytes
decoded by the pure `reg_value_from`) and `RegOpenKeyExW` /
`RegEnumKeyExW`; the tests with an in-memory registry
(`prod_env_audio_read_fake.rs`, PP's and SNV's layout as read on the boxes).
Nothing spawns a process: the network interfaces come from `GetIfTable2`,
power from the power API, the SoundGrid preferences from `std::fs`. A source scan
(`the_environment_reads_spawn_no_process`) refuses `std::process`,
`Command::new`, `CreateProcess`, `ShellExecute` in every reader.

**An audio adapter is found by the MAC its own software names, never by
name** (a reinstalled PC with other adapter names is covered), matched by
`adapter_for_mac` (below, shared by both):

- **SoundGrid** (`prod_env_audio_soundgrid.rs`): installed = the
  `HKLM\SYSTEM\CurrentControlSet\Services\SoundGridProtocol` key exists (no
  key = not installed: no SoundGrid facts, whatever its files say). Its
  adapter = the one whose MAC is the SoundGrid ASIO driver's chosen port:
  `<Configuration><LocalLanPort>` in
  `%APPDATA%\Waves Audio\Preferences\SoundGrid.Driver.preferences` (this
  process's own `APPDATA`: SongPlayer and its ASIO host run as the user
  whose driver they host, so it is the file the hosted driver reads; PP:
  user newlevel, `6c:24:08:e5:9c:91` = `soundgrid-pcie`). The file is read
  strictly (`chosen_port` / `element_text`, no XML crate, no regex): one
  `<Configuration>`, at most one `<LocalLanPort>` in it (`<x/>` = empty), a
  BOM skipped; twice, unclosed, attributes, a longer name, a comment inside
  `<Configuration>` or a value that is no MAC is a typed `PortError` →
  `unreadable:soundgrid`. No file, no `LocalLanPort` or an empty one =
  `soundgrid_port_unset`; a MAC on no adapter = `soundgrid_port_missing`;
  several adapters = unreadable.
  **Why not `Linkage\Bind`** (lane 1's first cut, measured on PP 13.10.2026,
  #255 comment 6138104246): it lists 14 `\Device\{GUID}` — soundgrid-pcie,
  two Wi-Fi Direct virtual adapters, the not-present kernel debugger
  adapter and about ten adapters that no longer exist (the Dante adapter
  and Wi-Fi have the binding disabled) — so gating it failed PP on
  adapters SoundGrid never uses.
- **The MAC match** (`adapter_for_mac`): the `GetIfTable2` row with that
  MAC that is a hardware interface and no filter module's
  (`InterfaceAndOperStatusFlags` bit 0 / bit 1; a filter repeats its
  adapter's MAC), the current address before the permanent one; none or
  several says why. (#255 item D deleted Dante Virtual Soundcard's
  `manager.json` reader and its note: DVS is not used, SongPlayer's Dante
  output is a native device, and on resolume-snv the file named a removed
  NIC. A PC with a Dante leg is checked by "The two-network standard"
  below.)
- **From the GUID** (`nic`): its instance in the network class
  (`Control\Class\{4d36e972-e325-11ce-bfc1-08002be10318}\<nnnn>`, only
  4-digit keys, `NetCfgInstanceId` equal, case ignored) holds `DriverDesc`,
  the settings and `DeviceInstanceID`; the connection
  (`Control\Network\{4D36E972-…}\{GUID}\Connection`) gives `Name` (shown)
  and `PnPInstanceId` (the instance when the class has none); the device's
  `Enum\<instance>\Service` is the driver service.

**The facts, their rule, evidence and gate status:**

| fact | read | rule | evidence | status |
|---|---|---|---|---|
| SoundGrid adapter's driver model | `Services\<svc>\Parameters\Wdf\KmdfLibraryVersion` | exists = NetAdapterCx, absent = NDIS (`driver_model`) | #233 A/B (4 loop events, +80 resyncs → 0 on NDIS); Microsoft's `executioncontext.cpp` (worker thread at priority 8); PP 13.10.2026: NDIS `rt640x64` has `Parameters\Wdf` with only `WdfMajor/MinorVersion`, NetAdapterCx `rtucx21x64` `KmdfLibraryVersion` 1.33 | **GATE** `soundgrid_nic_netadaptercx` |
| SoundGrid adapter's settings | the class instance: `*InterruptModeration`, `*FlowControl` (required: missing = `soundgrid_nic_setting:<name>` "chýba"), `*EEE`, `EnableGreenEthernet` / `GreenEthernet`, `PowerSavingMode` / `*PowerSavingMode`, `GigaLite` (the first name that exists; missing = fine), `PnPCapabilities` | every keyword 0; `PnPCapabilities` with `NDIS_DEVICE_DISABLE_PM` 0x08 set (ndis.h; the Power Management tab writes 24 = 0x18, KB 2740020 also 280 = 0x118; missing = 0 = Windows may turn it off); a value that is no number is wrong | Waves' SoundGrid PC guide (5.11.2025); PP's values 12.10.2026 (all 0, 24) | **GATE** `soundgrid_nic_setting:<interrupt_moderation\|flow_control\|eee\|green_ethernet\|power_saving\|gigalite\|power_management>` |
| SoundGrid adapter unreadable | any of the above failed / not found | — | — | **GATE** `unreadable:soundgrid_nic` |
| SoundGrid's chosen port | `SoundGrid.Driver.preferences` `LocalLanPort` (service installed) | a port chosen and on one hardware adapter | PP's file 13.10.2026 (above) | **GATE** `soundgrid_port_unset` ("SoundGrid nemá zvolený sieťový port — nastav ho v SoundGrid Studio / ovládači"), `soundgrid_port_missing` (names the MAC), `unreadable:soundgrid` (the service, the file, the interfaces) |
| `NoAutoUpdate` | `HKLM\SOFTWARE\Policies\Microsoft\Windows\WindowsUpdate\AU` | DWORD 1 (missing, another number or type = on) | a Windows Update driver push would undo PP's NDIS swap; both boxes 1 (12.10.2026) | **GATE** `windows_auto_update_on`, `unreadable:windows_update` |
| `ExcludeWUDriversInQualityUpdate` | `…\WindowsUpdate` | DWORD 1 (missing, another number or type = not excluded) | a driver push would undo PP's NDIS swap; PP 1 (set 12.10.2026), SNV lacked it until lane 2's setup set it at its first deploy | **GATE** since lane 2 (the setup applies it before every start) `windows_update_drivers_on`, `unreadable:windows_update` (ONE for either policy) |
| `AutoDownload` (#333) | `HKLM\SOFTWARE\Policies\Microsoft\WindowsStore` | DWORD 2 (missing, another number or type = the Store updates apps by itself) | dsync measured a Microsoft Store app update on PP (Microsoft.WindowsAppRuntime.2, 18.11.2026 23:03Z) as a 72–84 µs clock disturbance; `NoAutoUpdate` does not cover the Store; both boxes set by hand to 2 and read back 18.11.2026 | **GATE** `store_auto_updates_on`, `unreadable:windows_update` (the same ONE for any of the three policies; its Slovak text names Windows Update and the Store) |
| MMCSS | `HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Multimedia\SystemProfile` `SystemResponsiveness` 0, `NetworkThrottlingIndex` 0xFFFFFFFF; `…\Tasks\Pro Audio` `Priority` 6, `Scheduling Category` High (case and padding ignored) | each exact; missing = `mmcss:<name>` "chýba"; another type = unreadable | #210 part 2 (`vban-out.md`); both boxes hold | **GATE** `mmcss:<system_responsiveness\|network_throttling_index\|pro_audio_priority\|pro_audio_scheduling_category>`, `unreadable:mmcss` |
| power | `PowerGetActiveScheme`, `PowerReadFriendlyName`, `PowerReadACValueIndex(SUB_PROCESSOR, CPMINCORES)` | `CPMINCORES` < 100 = a note; Balanced or Power saver active = a note (`ECONOMY_SCHEMES`, any other scheme is the operator's) | Waves' guide; PP Bitsum Highest Performance 100 %, SNV High performance 100 %; PP's Lenovo Legion Toolkit puts Balanced back at every boot, so the setup sets no scheme | **report only** (the setup applies 100 on the active scheme; it stays a note here) |

Why the power API and not the registry: the registry holds only a scheme's
OWN values (`User\PowerSchemes\<scheme>\<sub>\<setting>`); a value left at
its default lives elsewhere, and a duplicated scheme (PP's Bitsum) has no
documented default. The power API is what `powercfg` itself calls, with no
process. `ERROR_FILE_NOT_FOUND` from the value read = the scheme has no such
setting: no read error, and the note "parkovanie jadier sa nepodarilo
zistiť".

**Report-only facts are notes, never problems** (`sp_core::prod_env::audio::notes`,
put on the status as `audio.notes` by the server): no power scheme, an
economy scheme, core parking under 100 % or unreadable. (The driver exclusion was a note in
lane 1; lane 2 made it a gate.) Their read errors still go to
`read_errors` (the gate prints read errors only next to a failure).

## The two-network standard (#255 item D: `prod_env_network.rs`)

dstack, the owner of the standard (dstack `docs/two-networks.md`, read it
with `gh api repos/zbynekdrlik/dstack/contents/docs/two-networks.md?ref=dev
-q .content | base64 -d`), decided on 10.11.2026: SongPlayer's gate asserts
§6 "Checking a PC" items 1–3, as gate problems, on a PC that HAS a Dante
leg. It replaced the DVS note.

- **A Dante leg** = the interface holding the address of an enabled `type:
  dante` audio output: its `ip`, or what its named adapter (`dante.nic`, #382)
  holds now (`dante_guard::leg::legs`; each address once). A named adapter
  with no address is the problem `dante_leg_no_address` and still a leg
  (`NetworkFacts::bare_nics`). `run` reads the outputs from the DB at each check
  (`prod_env::dante_legs`, then `next_check(platform, bound, dante)`: the
  direct read is `fn(&[Ipv4Addr]) -> DirectRead`). No such output (PP
  today) = nothing judged (the facts are still read and shown). The
  outputs unread = `unreadable:dante_outputs`.
- **The rules** (`network::problems`, pure; `sp_core::prod_env::network`
  names them, `EnvProblem::Network(NetProblem)`), after every other
  problem, each once:
  - §6.1 `two_networks_physical_nics`: exactly ONE physical adapter turned
    on AND connected; another physical one turned on is a problem even
    unplugged ("disabled in the OS, not just unplugged"; the text marks it
    "(odpojená)"). The adapters are WMI's `root\StandardCimv2`
    `MSFT_NetAdapter` rows (`SELECT Name, ConnectorPresent, Virtual, State,
    InterfaceOperationalStatus`, what `Get-NetAdapter -Physical` reads;
    `WmiRead::adapters` → `network::physical_nics`, merged by
    `with_adapters` into `NetworkFacts::physical`): physical =
    `ConnectorPresent` and not `Virtual`; turned on = `State` not 3
    (disabled; 0 unknown / 1 present / 2 started count as on); connected =
    `InterfaceOperationalStatus` 1. A row with no `ConnectorPresent` /
    `Virtual`, a physical one with no name / state / link, a failed query,
    or a list that filled `MAX_ROWS` 64 (it may have lost rows) =
    `unreadable:network_interfaces` (the reason in `read_errors` only while
    a leg exists). **Never `GetIfTable2` for this** (fixed 10.11.2026 after
    the SNV deploy's gate failed): a REMOVED adapter keeps its IP Helper row
    with the connector flag, admin up and an `OperStatus` other than 6 "not
    present" — resolume-snv's unplugged USB NIC "Dante"
    (`USB\VID_0BDA&PID_8153\0013000001`, Present False) read as an enabled
    physical NIC "Dante (odpojená)", while `MSFT_NetAdapter` /
    `Get-NetAdapter` list no such adapter (live on the box: `Ethernet 4`
    connector / not virtual / State 2 / oper 1, `Ethernet` and `Wi-Fi` State
    3 / oper 2, `Dante70` and Bluetooth PAN virtual with no connector).
    `a_removed_nic_s_stale_interface_row_is_no_enabled_physical_nic` holds
    both views. IP Helper's interfaces (`NetIf`: index, GUID, alias) only
    find the leg's holder and name the default routes;
  - §6.2 `two_networks_default_routes`: exactly one IPv4 0.0.0.0/0 route
    (`GetIpForwardTable2`, prefix length 0; a second gateway on the same
    interface counts too), named by interface alias (unknown index:
    "rozhranie N"); `dante_leg_default_route`: one goes through the leg;
  - §6.3, per leg in this order: `dante_leg_missing` (no interface holds
    the address: `GetUnicastIpAddressTable`), `unreadable:dante_leg` (any
    leg value unread, first), `dante_leg_default_route`,
    `dante_leg_gateway` (the configured gateways: `EnableDHCP` 1 →
    `DhcpDefaultGateway`, else `DefaultGateway`, under
    `Tcpip\Parameters\Interfaces\{GUID}`; a stale DHCP gateway of a static
    leg is not used), `dante_leg_metric` (`GetIpInterfaceTable`: metric
    900 and `UseAutomaticMetric` false), `dante_leg_dns_registration`
    (`RegistrationEnabled` 0; absent = Windows' default, on),
    `dante_leg_netbios` (`NetBT\Parameters\Interfaces\Tcpip_{GUID}`
    `NetbiosOptions` 2; absent = the DHCP default, a problem),
    `dante_leg_binding:ms_server` / `:ms_msclient`,
    `unreadable:dante_leg_bindings` (a component with no row for the leg,
    or WMI unread);
  - a list IP Helper could not give: `unreadable:network_interfaces`
    (interfaces or addresses: the leg's holder, after §6.2),
    `unreadable:default_routes`.
- **The leg's negotiated link (#346 part 2, dstack#425: resolume-pp's
  `Ethernet 4` came up at 100 Mbps half duplex after its 28.11.2026 boot,
  18.9 % ping loss, until a manual adapter restart)** —
  `prod_env_network_link.rs` (pure, `network::link`), after every other
  problem: each carrier of a leg (`leg_carriers`) that is a PHYSICAL
  adapter turned on and up, judged against ITS entry of dstack's NIC
  standard (`wired::link_wants`: the wired adapter of that name → its
  hardware id → `NicStandard::link_for`): `link:speed` against
  `MSFT_NetAdapter.Speed` shown as `Get-NetAdapter`'s `LinkSpeed`
  (`link::speed_text`: "2.5 Gbps", "1 Gbps", "100 Mbps"; any expected
  passes, the RTL8125 / RTL8168 entry lists two) → `dante_leg_link_slow`;
  `link:duplex` (`Full`) against `FullDuplex` → `dante_leg_link_half_duplex`;
  a speed or duplex WMI did not give → `unreadable:dante_leg_link` (once, its own code: a leg on the physical NIC itself can read `unreadable:dante_leg` too). Not
  judged: no leg, a virtual carrier (`Dante70`: Realtek's VLAN entry names
  no link), an adapter with no entry or no hardware id read (the wired check
  names those), two physical adapters up (no carrier known). The two values
  come in the same `MSFT_NetAdapter` query (`Speed` is a WMI uint64, handed
  over as a string: `u64_of` parses it). Status `two_networks.links`:
  `[{nic, speed, full_duplex}]` per physical adapter turned on. Texts:
  "sieťová karta „…“, ktorá nesie sieť Dante, sa pripojila rýchlosťou … (podľa
  štandardu sieťových kariet dstack má mať …)", "… v polovičnom duplexe (má
  byť plný duplex)". Tests: `prod_env_network_link_tests.rs`,
  `prod_env_tests_pp.rs::a_slow_half_duplex_link_on_the_leg_is_named`.
  The gate fails on the problems; `environment-gate.ts` names no link
  fact of its own. Not verified from here: the glue's VARIANT for `Speed`
  on the boxes (the next deploy's status shows `links`).
- **Where each fact comes from, and why.** Live facts (interfaces,
  addresses, routes, metric) from IP Helper, since they are what holds now;
  §6.1's physical adapters from WMI `MSFT_NetAdapter` (above);
  the configured gateway, DNS registration and NetBIOS from the registry
  (the values the adapter's TCP/IP and NetBT properties write; read through
  `RegistryRead`, so the walk runs over the in-memory registry on Linux);
  the bindings from WMI `root\StandardCimv2`
  `MSFT_NetAdapterBindingSettingData` (`SELECT Name, ComponentID, Enabled
  … WHERE ComponentID = 'ms_server' OR ComponentID = 'ms_msclient'`, what
  `Get-NetAdapterBinding` reads), in the existing bounded WMI pass
  (`WmiRead::bindings`, matched by the adapter's alias = `Name`, ASCII
  case ignored). Not the services' `Linkage\Bind`: NetCfg's private store,
  which lane 1 measured listing adapters that no longer exist. Nothing
  spawns a process. A bindings read error is a read error only while a
  leg exists. At most `MAX_ROWS` 64 binding rows: a leg whose rows did not
  fit reads as unreadable, never as unbound.
- **Glue** `prod_env_network_win.rs` (`read_network(dante_ips)`, one
  `table_rows!` macro over the four IP Helper tables, every fn
  `mutants::skip`; windows-sys feature `Win32_Networking_WinSock` for
  `AF_INET` / `SOCKADDR_INET`, an IPv4 `S_addr` is in network order:
  `to_ne_bytes`).
- **Status** `two_networks: {dante_ips, bare_nics, physical_enabled, physical_up,
  default_routes, legs: [{ip, nic, gateways, metric, automatic_metric,
  dns_registration, netbios_options, file_sharing_bound, client_bound}],
  links: [{nic, speed, full_duplex}]}` (#346: `links` per physical adapter
  turned on)
  (`null` off Windows or from an older server).
- **Gate** (`environment-gate.ts` `twoNetworkFailures`): `two_networks`
  missing or `dante_ips` null fails; with a leg, each fact by name
  (exactly one physical adapter on and the same one up, exactly one
  default route not the leg's, each leg: an interface, `gateways` [],
  metric 900, automatic false, DNS registration false, NetBIOS 2, sharing
  and client false). Logged as `[#255 two networks]`.
- **Not verified from here:** the IP Helper / WMI glue's reading on the
  boxes (the Windows CI job reads one of the runner's own addresses as a
  leg, `the_two_network_glue_reads_a_leg_on_windows`, readability only,
  the `physical` read included), the `MSFT_NetAdapter` glue's VARIANT
  types on the boxes (`State` / `InterfaceOperationalStatus` as `u32`, the
  two booleans), and the binding rows' `Name` on SNV. The next SNV
  deploy's `[#255 two networks]` line shows them.

## dstack's `dleg`: only listed programs use the Dante leg (dstack#629)

dstack's `dleg` (Windows filters, no firewall rules, so this check does not
count them) lets only the programs in
`C:\ProgramData\dstack\leg-allow\leg-allow.txt` bind or send on the Dante
address; any other gets error 10013 (`WSAEACCES`). dstack#629 says on which PC
it is installed: it ran on resolume-snv on 22.12.2026 from 02:26 to 04:04 CET
and was taken off, because it refused EVERY new outgoing TCP connection of an
unlisted program, on the LAN too.

- **yt-dlp failing on every playlist with 10013 while SongPlayer itself
  reaches the internet = `dleg`:** SongPlayer is listed, its children are not.
  They need the LAN, never the leg. Tell dstack.
- Listed for SongPlayer: `MediaPlayer.exe` and `sp-audio-host.exe` in
  `C:\Program Files\MediaPlayer`. Its children (yt-dlp, ffmpeg, Python,
  WebView2, UxPlay) need nothing there and stay refused.
- **A new or renamed SongPlayer exe that needs Dante is added to that list
  first (ask dstack), before the deploy that brings it.** Without it the
  native Dante output fails to bind.
- It does not keep NDI off the leg: the NDI library runs inside the listed
  `MediaPlayer.exe` (#357's own check stays).

## Where it shows

- `run` (spawned by `lib.rs::start`): a check at once, then every
  `CHECK_EVERY` (60 s), published into the process store (`global()`, a
  `std::sync::RwLock` copied out: no lock across an await).
- `GET /api/v1/status.environment` and `GET /api/v1/environment`:
  `sp_core::prod_env::EnvironmentStatus` = `{checked, ok, note, edition_id,
  product_name, build_number, ltsc, edition_allowed, defender_realtime,
  defender_passive, defender_protections_on, defender_mode, defender_antivirus_enabled,
  antivirus_on, firewall: {domain, private, public, mode: "off"|"dante_leg"|"other"|null,
  defaults: [{inbound, outbound}|null; 3], dante_leg_group_rules,
  block_rules_outside_group},
  audio: {soundgrid:
  "not_installed"|"unreadable"|"port_unset"|"port_missing"|"found",
  soundgrid_port_mac (12 hex digits), soundgrid_nic: NIC, windows_update: {no_auto_update,
  drivers_excluded, store_auto_updates_off}, mmcss: {system_responsiveness, network_throttling_index,
  pro_audio_priority, pro_audio_scheduling_category}, power: {scheme_guid,
  scheme_name, core_parking_min_cores_pct}, wired_nics: [{guid, name,
  description, values: [{keyword, value, ok}], ok}] | null, notes},
  two_networks: (#255 item D, above) | null, problems: [{code,
  text_sk}], read_errors, checked_at_ms}`; NIC = `{guid, name, description,
  service, driver_model: "ndis"|"netadaptercx"|null, kmdf_library_version,
  netadaptercx_keywords, settings: [{setting, keyword, value, ok}],
  settings_ok}` (`netadaptercx_keywords`: the driver key holds
  `*IfConnectorPresent`, a keyword only a NetAdapterCx INF writes per
  Microsoft's "INF files for NetAdapterCx client drivers": evidence, shown
  only). Before the first check: not checked, not ok. Off Windows: checked,
  ok, `note` "not Windows: …", the audio profile all null and no note.
- Problem codes (stable), in this order: `edition_not_allowed`,
  `unreadable:edition`, `unreadable:build`, `defender_realtime_on`,
  `defender_protection_on:<behavior_monitoring|ioav|on_access>`,
  `defender_passive_mode`, `unreadable:defender`, `antivirus_on`,
  `unreadable:antivirus`, `unreadable:firewall:<profile>` (each, then
  nothing else of the firewall), or (every profile off, a Dante leg, #340)
  `firewall_off_with_dante_leg` alone, or `firewall_on:<domain|private|public>`,
  or per profile `firewall_off:<p>` / `firewall_default_block:<p>` /
  `unreadable:firewall_defaults:<p>`, then `firewall_block_outside_group`,
  `firewall_group_incomplete`, `firewall_side_group_incomplete` (#409) /
  `unreadable:firewall_rules`; then #255's: SoundGrid's one of
  `unreadable:soundgrid` / `soundgrid_port_unset` / `soundgrid_port_missing`,
  or its adapter's `unreadable:soundgrid_nic`, `soundgrid_nic_netadaptercx`,
  `soundgrid_nic_setting:<name>` (in `NicSetting::ALL`'s order), then
  `unreadable:windows_update` (once, for either policy),
  `windows_auto_update_on`, `windows_update_drivers_on` (lane 2),
  `store_auto_updates_on` (#333), then
  `unreadable:mmcss` (once, first) and `mmcss:<name>`, then #285's
  `unreadable:wired_nics` or, per adapter, `unreadable:wired_nic` /
  `dante_nic_driver_old` (#337, #346) / `dante_nic_no_standard` (#346) /
  `wired_nic_not_offered:<keyword>` (#346) / `wired_nic_value:<keyword>`,
  then #255 item D's (above, "The
  two-network standard"), then #346's `unreadable:dante_leg_link` / `dante_leg_link_slow` /
  `dante_leg_link_half_duplex`; Slovak texts in
  `sp_core::prod_env::EnvProblem::text_sk` (an adapter named by its
  connection name, else its driver's description, else its GUID).
- Logs (`Reporter::step` → `LogStep`): ONE ERROR when the problems appear
  or change (another edition counts), ONE INFO when they clear, one INFO at
  the first check that holds, ONE WARN when only the read errors change
  (the same problems for another reason, a reason that comes or goes).
- Dashboard: the HealthBar polls `/api/v1/environment` every 10 s and shows
  the red `health-environment` segment "Prostredie: <first problem>"
  (`(+N)` for more), the rule + every problem as its tooltip
  (`sp_core::prod_env::label`, `HealthTone::Error` → `.health-error`). The
  bar's `data-environment` is the last poll's answer
  (`sp_core::prod_env::marker`: `unchecked` until the first answer, `ok`,
  `violated`): a spec asserts it BEFORE it asserts the segment's absence
  (an absent segment proves nothing before the WASM rendered the poll).
  Mock: `/__mock/environment {…}` over a holding default,
  `/__mock/environment-reset`; spec `e2e/health-environment.spec.ts`.
- #255: the report-only notes are the GREY `health-environment-notes`
  segment "Profil PC: N poznámka|poznámky|poznámok" (`notes_label`,
  `HealthTone::Off`), the notes and the power scheme as its tooltip, shown
  only while `audio.notes` is not empty; it never changes
  `data-environment` (the box still holds). The mock default sends no note; a spec
  sends `audio: {notes: […]}`.

## The gate

`e2e/post-deploy-environment.spec.ts`, in SNV's suite (`post-deploy.config.ts`
takes every `post-deploy*.spec.ts`) and PP's subset (`post-deploy-pp.config.ts`
lists it): polls `/api/v1/status` until `environment.checked` (60 s) and
judges THAT status (no second read), then FAILS (`environment-gate.ts`) on
every problem (`code: text`), on every fact that is not the production one
whatever `ok` says (`edition_allowed` true; `defender_realtime`,
`defender_passive` false; the firewall by its `mode`: `off` with every profile
false and (#340) `two_networks.dante_ips` empty or null, or `dante_leg` (#322) with every profile true, each
`defaults` entry 2 / 2, `dante_leg_group_rules` one of
`DANTE_LEG_GROUP_COUNTS` (#401: 12 or 10, the sizes of dstack's sets; the
names are the server's `firewall_group_incomplete`) and
`block_rules_outside_group` `[]` (any other mode, null and the old
`dstack155` included, fails: `firewallFailures`); `antivirus_on` and
`defender_protections_on` `[]`; #285: `audio.wired_nics` a non-empty list
with every adapter `ok`; a fact
missing from an older server reads null and fails; #255: `audio.soundgrid`
"not_installed", or "found" with `audio.soundgrid_nic` `driver_model` "ndis"
and `settings_ok` true,
`audio.windows_update.no_auto_update` true, `audio.windows_update.drivers_excluded`
true (lane 2), `audio.windows_update.store_auto_updates_off` true (#333), `audio.mmcss` 0 / 4294967295 / 6 / "High"), with the read
errors next to them, and on a missing, unchecked or
"not Windows" status; then the dashboard's bar reads
`data-environment="ok"` and shows no segment, the notes segment shows the
count of `audio.notes` (or nothing), console clean. The report-only facts
are logged (`[#255 report-only] …`) and never fail. Unit-tested by
`environment-gate.spec.ts` (mock suite).

A red gate means the BOX is wrong: fix the box (Defender real-time off and
its policy keys, the edition; the firewall is NEVER switched by us — off
on a PC with no Dante leg, else dstack's standard, which dstack sets up (#340: a leg with every profile off is `firewall_off_with_dante_leg`); #255: the SoundGrid adapter's
NDIS driver and settings, `NoAutoUpdate`, the driver exclusion, MMCSS),
never the gate. Everything but the edition and the NIC driver is what
`scripts/setup-prod-pc.ps1` applies: the deploy ran it before the start, so
read its log lines in the deploy job first ("Apply the production PC
profile": a BLOCKED line names what it cannot do for the operator). Defender's
real-time switch may need Tamper Protection off first (Windows Security
GUI); PP's and SNV's settings of 11.10.2026 are on the ticket; the NIC swap
and its rollback recipe are on #233 / PP `C:\ProgramData\SongPlayer\diag\nicswap\README.txt`.

## The setup script (#255 lane 2: `scripts/setup-prod-pc.ps1`)

Lane 1 CHECKS, the script APPLIES. Windows PowerShell 5.1 (the boxes'
shell; ASCII only, it is read as cp1252) and pwsh 7 (the Linux tests).
`$ErrorActionPreference = 'Stop'`, `Set-StrictMode -Version Latest`.

- **What it applies, in this order** (the plan's order):
  1. Windows Update: `…\WindowsUpdate\AU` `NoAutoUpdate` and
     `…\WindowsUpdate` `ExcludeWUDriversInQualityUpdate`, DWORD 1; then
     (#333, area `windows_store`) `HKLM:\SOFTWARE\Policies\Microsoft\WindowsStore`
     `AutoDownload`, DWORD 2 (the key created when absent);
  2. MMCSS: `SystemResponsiveness` 0, `NetworkThrottlingIndex` 0xFFFFFFFF
     (written as the Int32 -1), Pro Audio `Priority` 6, `Scheduling Category`
     REG_SZ `High` (a string that reads `High` with case and padding ignored
     holds, as in lane 1);
  3. the SoundGrid adapter, only with the `SoundGridProtocol` service key:
     found like lane 1 (the `<Configuration><LocalLanPort>` MAC; the current
     address before the permanent one; `Get-NetAdapter -Physical`; its
     instance key in the network class by `NetCfgInstanceId`, only the
     4-digit subkeys are opened: an administrator cannot read `Properties`),
     then `*InterruptModeration` / `*FlowControl` (required) and
     `*EEE` / `EnableGreenEthernet`|`GreenEthernet` /
     `PowerSavingMode`|`*PowerSavingMode` / `GigaLite` (first name that
     exists) to 0 with `Set-NetAdapterAdvancedProperty -RegistryKeyword …
     -RegistryValue 0 -NoRestart`, `PnPCapabilities` with 0x08 set (missing,
     0 or no number → 24, else the value | 8, DWORD in the instance key),
     then ONE `Restart-NetAdapter` per adapter that changed;
  4. power: `powercfg /setacvalueindex SCHEME_CURRENT SUB_PROCESSOR
     CPMINCORES 100` + `/setactive SCHEME_CURRENT` (never another scheme);
     read with `powercfg /qh` (the English label, else the second-to-last
     hex value: AC then DC end every language's output);
  5. Defender, as #233 recorded PP and SNV (11.10.2026): `Set-MpPreference`
     `DisableRealtimeMonitoring` / `DisableBehaviorMonitoring` /
     `DisableIOAVProtection` / `DisableScriptScanning` true,
     `MAPSReporting` 0, `SubmitSamplesConsent` 2 (only while the `WinDefend`
     service runs: stopped or missing = Defender off, nothing to set; another
     state = a blocker); the policy keys `…\Windows Defender\Real-Time
     Protection` `Disable{RealtimeMonitoring,BehaviorMonitoring,
     OnAccessProtection,ScanOnRealtimeEnable,IOAVProtection}` = 1;
  6. NDI (#416): `C:\ProgramData\NDI\ndi-config.v1.json`
     `ndi.rudp.send.enable` false, every other key kept, the file before the
     first change beside it as `ndi-config.v1.before-setup.json`. The file
     holds encrypted remote connections: never print it, PowerShell 5.1's
     JSON error included. NDI programs read it only at their start.
  The firewall is NEVER changed (#255, dstack#155: "must never turn
  profiles off again"; it turned every profile off until 10.11.2026):
  `Read-ProdPcFirewallStandard` reads the ACTIVE store (each profile's
  default actions; `Get-NetFirewallRule -Enabled True -Action Block`; every
  rule of (#322) `-Group 'dstack Dante leg'` (`Get-ProdPcFirewallGroup`),
  each with its `group`, `Get-NetFirewallInterfaceFilter`'s `InterfaceAlias` and
  `Get-NetFirewallApplicationFilter`'s `Program`; a cmdlet's ObjectNotFound
  = none, any other error throws) into the facts' `firewall_standard`, and
  `Add-ProdPcFirewallReview` (pure) gives BLOCKERS only, with lane 1's codes
  and the same "attempted" rule: `firewall_on:<p>`, `firewall_off:<p>`,
  `firewall_default_block:<p>`, `firewall_block_outside_group` (outside
  both groups: `Test-ProdPcRuleInGroup`; an enabled Block rule of the old
  group `dstack155` is one), `firewall_side_group_incomplete` (#409:
  `Get-ProdPcSideGroups`, judged from the enabled Block rules alone),
  `firewall_group_incomplete` (#401: by display name exactly one of
  `Get-ProdPcDanteLegRuleNames`' 12 (v0.6.295+) or
  `Get-ProdPcDanteLegRuleNamesBefore0_6_295`' 10, every one enabled Block;
  `Get-ProdPcRuleSetDifference` against the closest set, the current one on
  a tie, lists the missing and foreign names (a second rule of one name is
  foreign), padding and case ignored; a Rust test pins both lists to
  `DANTE_LEG_RULE_NAMES` / `DANTE_LEG_RULE_NAMES_BEFORE_0_6_295` and the
  group's name to `DANTE_LEG_GROUP`),
  `unreadable:firewall:<p>`, `unreadable:firewall_rules` (a profile on and
  no `firewall_standard`, or a group rule read with no group or another
  one: facts an older `-SaveFacts` wrote, read the box again),
  plus the script's own `firewall_group_interface` (naming each rule's
  interface: PP 17.12.2026 failed on it and the alias was not in the log;
  a group rule not bound
  to `Dante70` alone) and `firewall_group_songplayer` (a group rule whose
  program's file name is the app's exe, `MediaPlayer.exe` or (before #361)
  `SongPlayer.exe`, case ignored; the code keeps its name).
  Creating a group stays dstack's job; the script does not run dstack's
  `dante-leg.ps1 -Mode check` (the tool is not on the box).
  Not here: the NIC driver swap (lane 3), the Dante adapter, CPU
  reservation, the edition.
- **Shape:** READ every fact into one object (`Read-ProdPcFacts`, then a
  JSON round trip, so a live read has exactly a fixture's shape; the round
  trip is checked: a list that came back as no list throws, and Windows
  PowerShell 5.1's `System.Array` type data is removed first: it writes a
  wrapped array as `{"value": …, "Count": n}`), PLAN with the pure
  `Get-ProdPcPlan` (facts → ordered `{Area, Name, Current, Wanted, Reason}`
  + how to apply, ONLY what differs) and `Get-ProdPcBlockers` (what it
  cannot do for the operator, with lane 1's code: `soundgrid_port_unset`,
  `soundgrid_port_missing`, `unreadable:soundgrid`, `unreadable:soundgrid_nic`,
  `soundgrid_nic_setting:<required>` the driver lacks, `unreadable:defender`,
  `defender_realtime_on` with every setting off — Tamper Protection named
  when it is on), APPLY each action (`SET` before → after, one line each; an
  error is recorded and the rest goes on), RE-READ and verify (`OK` / `FAIL`
  per action; at most 3 reads 5 s apart while something applied reads
  otherwise or a new blocker shows: Defender's status lags
  `Set-MpPreference`). Any error, mismatch or blocker = exit 1 naming it; a
  second run plans nothing.
- **Modes:** default apply (elevated, else exit 3; not Windows = exit 3);
  `-Plan` reads and prints, changes nothing, exit 0 (blockers printed, still
  0); `-Plan -FactsJson <file>` plans from a fixture (never applies: without
  `-Plan` exit 2); `-SaveFacts <file>` writes the facts read (to capture a
  box as a fixture). Under iex / a scriptblock it never `exit`s (that would
  close the operator's window): the code goes to `$LASTEXITCODE`.
- **A new PC** (elevated Windows PowerShell, a fresh window: it sets strict
  mode in that session):
  `irm https://raw.githubusercontent.com/zbynekdrlik/songplayer/main/scripts/setup-prod-pc.ps1 | iex`;
  the plan only: `& ([scriptblock]::Create((irm <same url>))) -Plan`.
- **Whose `%APPDATA%`:** lane 1 reads SongPlayer's own (the driver hosted
  in SongPlayer's ASIO host reads that file). The deploy runs as the
  runner's account: `scripts/setup-runner.ps1` registers the runner task as
  the console user (Interactive, Highest), SongPlayer's task runs as
  `Resolume` on SNV (ci.yml registers it) and `newlevel` at PP (phase 0) —
  which user the runner is on each box was not read (no box is touched by
  this lane). So the script never assumes: it takes the app's scheduled
  task's principal (#361: the task `MediaPlayer`, else `SongPlayer`: the
  profile runs before the deploy's cut-over moves the task, so the first
  deploy after the rename reads the old one) (`UserId`, a SID or an account translated to
  one), and that user's AppData: this process's own when it is that user,
  else the loaded hive's `User Shell Folders\AppData` with `%USERPROFILE%`
  = `ProfileList\<SID>\ProfileImagePath`, else `<profile>\AppData\Roaming`.
  No task yet (a new PC): the user running the script. Two tasks of the
  chosen name: unreadable.
- **Where it runs** (between the stop and the start, never while SongPlayer
  runs; `scripts/tests/test_setup_prod_pc_workflows.py` walks every
  PowerShell step of both workflows in order and fails on a start after a
  stop with no run in between, plus the shapes below):
  - ci.yml "Deploy to win-resolume": the step "Apply the production PC
    profile (scripts/setup-prod-pc.ps1)" after "Deploy SongPlayer" (stop +
    install, `id: deploy`), a child `powershell.exe -File` with
    `timeout-minutes: 5`; "Configure auto-start and launch" is
    `if: ${{ !cancelled() && steps.deploy.outcome == 'success' }}`, so a
    failed or hung profile step still starts SongPlayer and the job fails;
  - ci.yml "Restart SongPlayer" (E2E): after the stop, a child process
    started from a `ProcessStartInfo` (`UseShellExecute = $false`: no window
    on the live box) waited for 5 min at most (the step has no bound of its
    own), killed past it; the relaunch always runs, then the step fails on a
    non-zero `$prodPcExit`; the fallback's second stop runs it again;
  - deploy-pp.yml: its own step after "Install SongPlayer…", before the
    `always()` "Start SongPlayer", `timeout-minutes: 5`. PP's dispatch runs
    main's workflow: PP gets the step with the next release.
- **The firewall's Windows reads** run first on CI's Build (Windows) job
  (`-Plan` on the runner: the ActiveStore cmdlets and the ObjectNotFound
  path, its own firewall judged, `-Plan` exits 0 whatever it blocks); the
  boxes' standard (the group's rules on `Dante70`) is first read by a deploy.
- **Tests:** `scripts/tests/setup-prod-pc.Tests.ps1` (Pester 5, pwsh 7 on
  ubuntu; the functions are loaded from the script's syntax tree, nothing
  runs at load): the MAC rule, PP's preferences verbatim and every
  malformed shape, the PnPCapabilities bit math, the DWORD conversions,
  `powercfg`'s AC index, the plan on PP (empty), SNV (exactly
  `ExcludeWUDriversInQualityUpdate`; its firewall is dstack's generic filter as
  the box reads since 13.11.2026, the rule rows written from dstack's
  script), a fresh PC (all 26 actions, in order; its firewall off), every
  firewall blocker and that no state ever plans a firewall action,
  #322's generic filter (`snv.json`'s firewall: the rule set
  dante-leg.ps1 creates, rule Names placeholders for Windows' GUIDs; the
  separate `snv-dante-leg.json` is gone with the old group) holding and
  every departure from it, a leftover rule of the old group `dstack155`
  read as a Block rule outside the group,
  a second run after its own changes (empty, through a JSON round trip),
  each blocker, Defender's service states, and the script itself in
  `-Plan -FactsJson` mode (exit codes 0 / 2 / 3, `-SaveFacts`); fixtures
  `scripts/tests/fixtures/prod-pc/{pp,snv,fresh}.json` (PP and SNV from
  lane 1's live values of 13.10.2026; capture a box with `-Plan -SaveFacts`
  to refresh one). CI: the job "Production PC setup (Pester +
  PSScriptAnalyzer)" (in the Gate's needs; fails when no test ran, any
  skipped, or PSScriptAnalyzer reports an error or syntax Windows
  PowerShell 5.1 cannot run, `PSUseCompatibleSyntax`), and Build (Windows)
  runs `-Plan` on the runner under 5.1 (the read glue, read only) and the
  adapter read + the other-user AppData branch directly.
  **Locally (dev1 has no pwsh, #322):** fetch PowerShell's release tarball
  (`powershell-7.4.6-linux-x64.tar.gz` from PowerShell's GitHub releases)
  into the scratchpad, `Install-Module Pester -MinimumVersion 5.5.0
  -SkipPublisherCheck` and `PSScriptAnalyzer` (CurrentUser), then run CI's
  own configuration with `Import-Module Pester -RequiredVersion 5.6.1`
  (the install also pulls 6.x) from a scratch `.ps1`.
- **Known limits:** the Defender MAPS / sample-submission values and the
  Defender policy keys were not read back by lane 1 on the boxes; PP and
  SNV were set that way on 11.10.2026 (#233), so their first run is
  expected to plan nothing there — if one does, it is applied (and logged).
  A keyword with no advanced property (no `ndi\params` entry) fails
  `Set-NetAdapterAdvancedProperty` and is reported, never written around.

## Tests

- `crates/sp-core/src/prod_env_tests.rs`: every code and Slovak text, the
  wire shape by name, a missing status, the label (none / one / +1 / +2),
  the marker.
- `crates/sp-server/src/prod_env_tests.rs`: the edition table (LTSC at any
  build; IoTEnterprise / IoTEnterpriseK at 22000 and up, not 21999 or
  19045, undecided with no build; the rest never), the verdict per problem
  and in order, the status of a check, the log steps (read errors
  included), `apply` into a private store, both routes through the real
  router (serialized on `GLOBAL`: they publish into the process store).
- `crates/sp-server/src/prod_env_read_tests.rs`: the active store's rows,
  the registry fallback (the policy over the local value, the older
  StandardProfile policy for private + public only), Defender's read, mode
  and service fallback, the productState decoder, Defender's own entry,
  the antivirus list's failures, the build, and `facts_from` end to end.
- `crates/sp-server/src/prod_env_reader_tests.rs`: the bounded reader (a
  hung read waited for three times and never started twice; a read that
  finished late dropped and read afresh; a panicking read), `next_check`,
  and on the Windows CI job `the_windows_glue_reads_what_windows_itself_reports`:
  Build (Windows) first reads the runner with Windows' own cmdlets
  (`Get-MpComputerStatus` RealTimeProtectionEnabled + AMRunningMode,
  `Get-NetFirewallProfile -PolicyStore ActiveStore`, `Win32_OperatingSystem`
  BuildNumber) into `SP_ENV_EXPECT_*` (read only, the runner is never
  changed), and the glue's facts must equal them, with no read error.
- #255: `crates/sp-core/src/prod_env_audio_tests.rs` (the names, labels and
  production values, the adapter's name, every note and its order, the
  wire shape) and `prod_env_tests.rs` (every audio code and Slovak text,
  the rule, the notes segment and its Slovak count);
  `crates/sp-server/src/prod_env_audio_tests.rs` (the settings' rules,
  `PnPCapabilities`' bit, the driver model, one adapter's problems in
  order, MMCSS, Windows Update's two policies (lane 2: every pair of
  read / not set / unread), the whole profile, the view);
  `prod_env_audio_read_tests.rs` (the raw values, the network class, one
  adapter over the in-memory registry, every way a read fails, the
  no-process scan), `prod_env_audio_soundgrid_tests.rs` (PP's preferences
  verbatim, every malformed shape, unset / missing / unreadable / found,
  not installed whatever the file) and `prod_env_audio_read_tests_profile.rs` (a file read,
  the MAC, the interfaces, the policies, MMCSS, power, PP's and SNV's
  whole profile) over `prod_env_audio_read_fake.rs`; and on the Windows
  job `the_audio_glue_reads_what_windows_itself_reports`: the same CI step
  also reads MMCSS and Windows Update (`Get-ItemProperty`), the active
  scheme and `CPMINCORES` (`powercfg /getactivescheme`, `powercfg /qh`),
  one enabled physical adapter (`Win32_NetworkAdapter`: GUID, service, MAC,
  connection name) and its service's `Parameters\Wdf` into
  `SP_ENV_EXPECT_{MMCSS,WU,POWER,NIC}`; the glue must read the same, find
  that adapter by GUID with no error and list its MAC in `GetIfTable2`
  (the runner has no SoundGrid).
- #255 item D: `crates/sp-core/src/prod_env_network_tests.rs` (every code
  and Slovak text, the wire shape) and
  `crates/sp-server/src/prod_env_network_tests.rs` (resolume-snv as
  dstack set it up holds; each §6.1–6.3 departure in order; no Dante leg
  is not judged; every unread value and list says why); the verdict and the
  status in `prod_env_tests.rs`, the bindings' merge in
  `prod_env_read_tests.rs`, the outputs' addresses through `next_check` in
  `prod_env_reader_tests.rs`; mock `environment-gate.spec.ts`.

## Review 12.10.2026 (all fixed)

1. The older StandardProfile firewall policy was not read (policy on +
   local off read off): the active store decides now, the registry
   fallback counts that policy.
2. Defender in passive / EDR block mode and third-party antivirus were not
   checked: `defender_passive_mode`, `antivirus_on`.
3. Defender stopped / uninstalled read `unreadable:defender`: the service
   fallback.
4. Nothing proved the Defender read can say anything but "off": the
   Windows job compares the glue with Windows' own cmdlets.
5. The specs' "no segment" passed before the WASM rendered: the
   `data-environment` marker.
6. One 30 s bound covered the registry and WMI, and `ConnectServer` had no
   wait bound: the registry is read directly, only WMI is bounded,
   `WBEM_FLAG_CONNECT_USE_MAX_WAIT`.
7. A late read was published as fresh: a finished stale read is dropped.
8. A changed unreadable reason logged nothing: one WARN.
9. The gate trusted `ok` alone: every production fact by name.
10. The post-deploy spec read the status twice: it judges the polled one.
11. `IoTEnterpriseK` was refused and Windows 10 IoT Enterprise allowed:
    both IoT Enterprise editions on Windows 11 only.
12. The ASIO host's stalled-pipe test had lost its exact pin (bursts now).

## Known limits

- The productState word is undocumented (decoded as every tool does); a
  product that registers no state reads `unreadable:antivirus`, never fine.
- The registry fallback is conservative (any set policy on = on) and does
  not see MDM / CSP firewall settings; it decides only while the active
  store cannot be read, and says so.
- The Windows job proves the glue agrees with Windows on the RUNNER's
  values (whatever its Defender and firewall are); a box's own values are
  first checked by the post-deploy gate (SNV / PP).
- #255: the driver-model rule (`KmdfLibraryVersion` = NetAdapterCx) is the
  one measured on PP (13.10.2026). An NDIS-WDF miniport whose INF declares
  a KMDF service would read NetAdapterCx too (a false gate failure, never a
  false pass); `kmdf_library_version` and `netadaptercx_keywords` are on
  the status to confirm the model on SNV and PP.
- #255: the SoundGrid preferences are read from SongPlayer's own
  `%APPDATA%` (the env var): a SongPlayer started without the user's
  environment reads "%APPDATA% is not set" → `unreadable:soundgrid` (a
  visible failure, never a pass). A user who chooses another port in
  SoundGrid Studio moves the gate with it at the next minute's check.

## Diagnosing an audio disturbance on a box: the method that found this

- **Measure on the driver, not by ear:** the ASIO output's `resyncs`,
  `hard_recentres`, `callback_gap_max_ms`, `late_callbacks` and
  `fast_callbacks` on `GET /api/v1/program` `outputs[i].asio`. Read them
  before and after a single trigger (`POST /api/v1/youtube/probe` spawns one
  yt-dlp), and repeat 3–4 times: one sample proves nothing (one probe in
  four read 0).
- **A/B/A, or it is a guess:** the Defender verdict held only once the
  change (a Defender `ExclusionProcess`), its removal and the change again
  all read as predicted. Two earlier "proofs" (the driver sharing
  SongPlayer's process, handle inheritance) were single comparisons and
  were wrong.
- **The MCP shell is a confounded control:** `mcp__win-*__Shell` runs at
  **BelowNormal** (its python parent is BelowNormal) and its children
  inherit it. A shell-launched process is therefore not a like-for-like
  stand-in for one SongPlayer launches (Normal). Raise the shell first
  (`[Diagnostics.Process]::GetCurrentProcess().PriorityClass='Normal'`) and
  still treat the result with care: Defender treated the two launches
  differently anyway.
- **The kernel trace that pinned it:** the Windows Performance Toolkit is on
  PP (`C:\Program Files (x86)\Windows Kits\10\Windows Performance
  Toolkit\xperf.exe`, installed 11.10.2026).
  - Record: `xperf -on PROC_THREAD+LOADER+DPC+INTERRUPT+CSWITCH+DISPATCHER+PROFILE
    -stackwalk CSwitch+Profile -BufferSize 1024 -MaxBuffers 1024 -f k.etl`,
    trigger, then `xperf -stop -d trace.etl`.
  - Close LatencyMon first: it holds the NT Kernel Logger.
  - Starting or stopping a kernel trace itself causes SG resyncs, so do not
    time a measurement across it.
  - `-a tracestats` gives the absolute start, which lines the trace up with
    the host log's WARN times.
  - `-a process` gives the process starts. Never print the command lines:
    `-a dumper` includes them.
  - `-a dpcisr -range` gives per-module DPC/ISR time.
  - `-a dumper -range` gives CSwitch/ReadyThread per thread: the SG audio
    thread's wake-ups turned 13 / 7.5 / 4.2 / 3.4 / 16.5 ms instead of
    10.7, ~60 ms after the process start.

## Every network adapter, not only SoundGrid's (#285, the owner, 7.11.2026)

"pravdaze usb sietovka musi byt spravne nastavena!!! to je vseobecne pravidlo vsade kde mame nejaku sietovku!!!" A setting a driver does not offer is a finding to solve, never a step to drop.

**#346 part 1 (the owner, 20.11.2026: one Realtek NIC standard, not one per project): the GATE reads dstack's NIC standard.** The source is `docs/nic-standard.json` (dstack#465, schema `dstack-nic-standard/2`) as the PINNED `dstack` crate embeds it, `dstack::lso::standard::FILE` (the tag in `crates/sp-server/Cargo.toml`, bumped with the Dante crates; dstack's own test keeps the copy byte-equal to its `docs/`). Read the file at the pin: `~/.cargo/git/checkouts/dstack-*/<rev>/crates/dstack/nic-standard.json` (`<rev>` from `Cargo.lock`), never `dev`. SongPlayer's copies `RTL8156_DEVICE`, `RTL8156_VALUES`, `WHERE_PRESENT`, `is_rtl8156` and `wired::wanted` are DELETED. **#346 part 2 (dstack v0.6.251, standard version 10):** `ALWAYS` is deleted too; the every-NIC rules are the file's `eee` AND `every_nic` (`*FlowControl`, `EnableExtraPowerSaving`, `GigaLite`, `*SelectiveSuspend`), read through dstack's `Standard::eee` / `every_nic` (`NicStandard::wired`, dstack's `wired_windows_keywords` order, a test compares them). What stays SongPlayer's own: `PnPCapabilities` with 0x08. The setup script reads the same file (below, "The script"), and the link gate judges the leg's negotiated link ("The two-network standard", the link bullet).
- `prod_env_nic_standard.rs` (pure, child `wired::nic_standard`): `NicStandard::parse` takes dstack's own `Standard` (entries' match + driver rule) and parses what dstack's struct leaves out, each entry's `values[]` and `eee.windows`, from the same text into typed structs (an unknown `compare` / `absent` or a value with no `expected` is an ERROR, never "nothing to judge"); `values_for(hardware_id)` finds the entry with dstack's `windows_entry` (a prefix of the device's FIRST hardware id, any case: `Enum\<device>\HardwareID`'s first entry, else the class key's `MatchingDeviceId`, else the device instance id, `wired::hardware_id`; a software adapter such as the Realtek VLAN miniport has an instance id like `ROOT\NET\0000`, not its `RTK_VLANMP`); `driver(&DriverFacts)` maps dstack's `driver_verdict` (Standard / Other = holds; Bad / File / Old = `NotStandard { wanted }`; Unknown, a Realtek chip with no entry = `NoEntry`); `embedded()` parses `FILE` once. Judged from an entry: `compare` equals (trimmed, any case) / bits / contains, `absent: pass`, every status but `report` (an `open` value is the standard's until measured). Left out: `profile: low_latency` (SongPlayer's PCs run the normal profile). `link:speed` / `link:duplex` are no registry value: parsed into their own list, `NicStandard::link_for`, for the link gate. The every-NIC rules' display-name pattern is not read (no `Ndi\Params` description read).
- Every adapter (`wired::Rule`, `wired::rules`): every keyword of the file's `eee` then `every_nic` Windows lists (each once; a value in its rule's `off`; `Every`), then `PnPCapabilities` (`PnP`), then (on a leg) the entry's values not listed yet (`Leg`). An `Every` keyword with no value in the class key is judged by the default its driver declares (`Ndi\Params\<keyword>\default`, `wired::value_of`), as dstack's checker judges it: no value and no declared default = the driver does not offer it = it PASSES (the standard's `every_nic`; part 1's `ALWAYS` failed a missing flow-control / power keyword). A value in the class key is judged even when the driver does not declare the keyword (dstack's checker reads `-AllProperties`, which lists it). A keyword an entry ALSO names (the RTL8156B entry lists `*FlowControl`, `*SelectiveSuspend` … with `absent: fail`) is ONE value judged by BOTH (dstack#551, settled in standard version 13, dstack v0.6.257, pinned 7.12.2026): `Rule::Every(rule, Some(entry))`; everywhere the every-NIC rule, and on a Dante leg (the one adapter whose entry SongPlayer judges) the entry beside it, either FAIL fails, and the ENTRY's absent decides a keyword with no value written (`verdict(value, on_leg)`). **"Absent" = no value written**, hidden registry-only keywords included (dstack's checker reads `Get-NetAdapterAdvancedProperty -AllProperties`), never "not declared in `Ndi\Params`": the 11.19 RTL8156B driver declares none of these 8 keywords and resolume-snv passes because setup wrote `0` for each (read live 7.12.2026). A leg carrier with one of them unwritten reads `wired_nic_value:<keyword>` "chýba"; the script writes them on the carrier offered or not (`$legShared` in `Add-ProdPcEveryNicReview`). Off the leg absent still passes. `*InterruptModeration` / `PowerSavingMode` are no every-NIC values (entries' values, and the SoundGrid adapter's own check keeps `*InterruptModeration`).
- The adapter that CARRIES a Dante leg (`carries_a_leg`, unchanged #255 scope; dstack's file scope "every Realtek NIC up on a PC with a Dante leg" would also reach PP's SoundGrid `rt640x64` and is not taken yet): every value of the entry its device instance matches, not already listed (`Leg`; `wired::judged` hides them off the leg), and its DRIVER: `driver_facts` reads the class key's `ProviderName` / `DriverVersion` / `DriverDesc`, that hardware id, and the file of `Enum\<device>\Service`'s `ImagePath` (`dstack::lso::standard::driver_file`). `NotStandard` = `dante_nic_driver_old` with `wanted` ("ovládač rtucx22x64.sys 11.19.602.2025 alebo novší / rtu56cx22x64.sys 1156.22.113.2026 alebo novší (RTL8156B)"); `NoEntry` = `dante_nic_no_standard`; a driver fact that cannot be read = `unreadable:wired_nic` on the leg only. #337's "keyword not offered" is now split: under a driver the standard does not allow, the driver problem explains it (not named again); under the standard's driver it is `wired_nic_not_offered:<keyword>` (never "install the driver you already run"); an entry's `absent: pass` keyword holds when not offered. One driver problem per adapter, before its value problems.
- Consequence to expect on the boxes: the leg's adapter is now judged on ~25 values (offloads, LSO, jumbo, `*SpeedDuplex`, receive queue...) instead of 2. A red gate there = the box differs from dstack's standard; since part 2 `setup-prod-pc.ps1` sets the same entry, so a deploy sets what it can and blocks on what it cannot.
- Tests: `prod_env_nic_standard_tests.rs` (the pinned file parses, its RTL8156 queue, left-out values, the link list, matching, compares, a shape it does not know, the driver verdict, the every-NIC rules = dstack's); `prod_env_audio_wired_tests.rs` (the every-NIC rules: not offered passes, a value or a driver default on fails; `the_setup_scripts_test_standard_is_the_pinned_file`); `prod_env_audio_wired_tests_standard.rs` (the leg's adapter against the entry and driver; the script keeps no copy of the standard and blocks under the gate's codes); `prod_env_tests_pp.rs` (PP / SNV through the whole verdict, the link end to end). Fixtures build the entry's values FROM the embedded file, so a tag bump that changes a value moves them with it; the generic wired tests use an Intel adapter, which no entry judges.

- **The script (#346 part 2): `Add-ProdPcEveryNicReview`, run last, from dstack's NIC standard.** It fetches `https://raw.githubusercontent.com/zbynekdrlik/dstack/<tag>/docs/nic-standard.json`, `<tag>` = `Get-ProdPcDstackTag` (`Read-ProdPcNicStandard`, `ConvertFrom-ProdPcNicStandard`: schema `dstack-nic-standard/2`, both every-NIC rules and the adapters, else it throws and the run fails, exit 1). `scripts/tests/test_setup_prod_pc_dstack_tag.py` (Eval Checks pytest) fails when that tag is not the dstack crates' tag in `crates/sp-server/Cargo.toml`: a pin bump moves both. A tag is a name that can move, so the fetched bytes must also hash to `Get-ProdPcNicStandardSha256` (`Assert-ProdPcNicStandardBytes`, else it throws: the script never sets a standard the gate does not judge by; review round 2), and the same pytest holds that hash to the fixture's sha256 (a pin bump: the new hash too). The fetch is `System.Net.WebClient.DownloadData` (the raw bytes, for the hash). Every deploy and the Windows `-Plan` step therefore need raw.githubusercontent.com: unreachable = exit 1, the profile not applied, the step red, SongPlayer still started. The standard goes on the facts as `nic_standard` after the read (never into a `-SaveFacts` capture); `-Plan -FactsJson` needs `-NicStandard <file>` (exit 2 without: a fixture never fetches). The tests read `scripts/tests/fixtures/prod-pc/nic-standard.json`, kept byte-equal (exact bytes, no line-ending normalisation: the sha256 pin depends on it) to the pinned crate's file by `the_setup_scripts_test_standard_is_the_pinned_file` (a tag bump: copy dstack's `docs/nic-standard.json` of that tag there). The live read takes every keyword the standard names (`Get-ProdPcStandardKeywords`) from each adapter's class key, and its first hardware id (`Get-PnpDeviceProperty … DEVPKEY_Device_HardwareIds`, fact `hardware_id`; an older capture's `pnp_device_id` stands in).
  - Every adapter of media `802.3` neither `Disabled` nor `Not Present`: each every-NIC keyword (`Get-ProdPcWiredRules`: `eee`'s then `every_nic`'s) at its rule's first `off` value, REG_SZ in the class key (`nic_value`), where the driver offers it (`driver_keywords`; unread = offered) or a value is there; a keyword not offered with no value passes (the standard). `PnPCapabilities` with 0x08. One restart per adapter (the uplink the runner uses included, when its values differ). What the SoundGrid review acts on is not acted on twice, and a required keyword its driver lacks stays the SoundGrid blocker: never written around. Its own blocker is `unreadable:wired_nic`.
  - The adapter carrying the Dante leg (`Add-ProdPcLegEntryReview`): its entry (`Find-ProdPcNicEntry`, a prefix of the first hardware id), each value `Get-ProdPcEntryValues` gives (the gate's choice: no `report`, the normal profile, no link) that no every-NIC rule or `PnPCapabilities` sets, through the driver (`nic_advanced`): equals → the first expected, bits → OR'd into the value read, contains → the blocker `wired_nic_value:<keyword>` (no value to write); a missing `absent: pass` value is left to the driver. A keyword the driver does not offer (absent not passing) is ONE blocker `dante_nic_driver_old` naming those keywords and the entry's drivers (`Format-ProdPcEntryDrivers`), never set; a Realtek chip (`Test-ProdPcRealtek`: its hardware id, or a description or the class key's driver `ProviderName` (fact `provider_name`) naming Realtek, as dstack's `realtek()` and so the gate know one; review round 2) with no entry is `dante_nic_no_standard`. The gate's codes, pinned by `the_setup_script_reads_the_standard_and_blocks_under_the_gates_codes`, which also fails on any chip id, queue value or driver version written into the script.
  - The fixtures `pp-dante-old-driver.json` / `pp-dante-firewall-off.json` list the RTL8156B entry's keywords offered at the standard's values (written from the standard, NOT captured; part 2 rewrote them), soundgrid-pcie's driver list = its values.
  - Not verified from here: `Get-PnpDeviceProperty` and the fetch on the boxes (the Build (Windows) `-Plan` reads the runner first, then the next deploy's "Apply the production PC profile" log).
- Written straight to the class key because `Set-NetAdapterAdvancedProperty` refuses a keyword the driver does not offer. resolume-snv's RTL8153 (`rtucx22x64`, NetAdapterCx) offers none of them, and neither does the inbox `rtux64w10` section for that model; both INFs delete these values at install, so the next deploy puts them back after a driver update.
- Not proven: that a driver honours a value it hides. NDIS keeps reading `SelectiveSuspend : Enabled` on that NIC and Windows has no read of the PHY's EEE state. Say so; never report it as verified.
- A restart of an adapter other than SongPlayer's own stops nothing here: the script runs between SongPlayer's stop and start, and dstack has no link-flap recovery, so never restart the Dante NIC with SongPlayer running.
- Radios are not in the script: resolume-snv's unused Wi-Fi was disabled by hand on 7.11.2026.
- **The RTL8156's transmit queue** (history; since #346 part 1 the GATE and since part 2 the SCRIPT take these values from dstack's standard, above: the script functions this bullet names are deleted) (#255 / #285, dstack's receiver A/B of 10.11.2026, dstack being the owner of the two-network standard): a Realtek RTL8156 USB 2.5GbE adapter ("Realtek Gaming USB 2.5GbE Family Controller"; resolume-snv's `Ethernet 4`, `rtucx22x64` 11.19.602.2025; PP's `Ethernet 4` is one too: on `rtucx21x64` 11.4.211.2022, which offers neither keyword, as read on 11.11.2026; per #337 it carries PP's Dante leg since 18.11.2026 and is on 11.19.602.2025 at 8 / 64 now, not re-read by the lane that wrote this) holds "Transmit URBs" = `PendingTransmits` 8 and "Transmit Buffers" = `TransmitBufferLen` 64 (were 3 / 18: receivers' reorders ~9/h → ~3/h, the FOH card's peak 9.6 → 4.7 ms). The keywords were read live on resolume-snv with `Get-NetAdapterAdvancedProperty` (also there, untouched: `PendingReceives` 6, `ReceiveBufferLen` 16). It is known by its hardware id, never its name: a PnP device id starting `USB\VID_0BDA&PID_8156` followed by nothing, `\` or `&` (ASCII case ignored; `Test-ProdPcRtl8156` / `is_rtl8156`). The script reads `Get-NetAdapter`'s `PnPDeviceID` into each adapter's `pnp_device_id` and plans `Get-ProdPcRtl8156Values` (area `nic`, kind `nic_advanced`, after every other value of the adapter, so its one restart covers them) through the DRIVER (`Set-NetAdapterAdvancedProperty -RegistryKeyword`: the driver offers both and checks the range), even on an adapter whose `PnPCapabilities` the SoundGrid review sets. The gate reads each wired adapter's device instance (the class instance's `DeviceInstanceID`, else the connection's `PnPInstanceId`; neither = `unreadable:wired_nic`, "names no device instance": whether the rule applies is unknown) and, on an RTL8156, `RTL8156_VALUES` after `PnPCapabilities`: each must be EXACTLY its value (`wired::wanted`; 0 or 128 is wrong), a missing one is `wired_nic_value:<keyword>` "chýba". A test compares the hardware id and the pairs with the script's. Not verified from here: Windows glue (`PnPDeviceID`, `Set-NetAdapterAdvancedProperty` on the box) — the first deploy's log shows it.
- **Scope (#255, 11.11.2026, the owner: Dante is ONE audio path and several NICs + a VLAN ONE network layout, a PC without them passes clean; dstack two-networks §6, dstack PR 179):** the RTL8156's 8 / 64 apply ONLY on the adapter that CARRIES a Dante leg (a driver there that does not offer a keyword is too old, #337, next bullet). Gate: `network::leg_carriers` (each leg's own interface, and behind the `Dante70` VLAN the one physical adapter on and connected; none with no enabled Dante output or the outputs unread) → `wired::judged` (off a carrier the two values are neither a problem nor shown); `WiredValue::offered` = the class key's `Ndi\Params` lists the keyword (unread = offered). Script: fact `dante_leg` (`Read-ProdPcDanteLeg`: an adapter `Dante70` there and on — a leftover `Not Present` one, a removed VLAN, or a `Disabled` one is no leg; dstack's standard names the leg `Dante70`, so a Dante output on an adapter named otherwise gets no plan from the script while the gate, which follows the output's address, still names the values) and each adapter's `driver_keywords` (`Ndi\Params`); `Test-ProdPcDanteLeg`, `Get-ProdPcDanteCarrier` (the physical adapter named `Dante70`, else the one `Up`), `Test-ProdPcDriverOffers`: planned only on the carrier. PP as it was on 11.11.2026 (no Dante output, no `Dante70`; RTL8156 driver 11.4.211.2022 offers neither) plans nothing and reads no problem: Pester "plans nothing and blocks nothing on PP", Rust `prod_env_tests_pp.rs`. The audit of 11.11.2026 found no other Dante / VLAN / single-NIC rule acting on a PC with no leg: the two-network §6 checks already judge only with a leg, the firewall's `off` state is #233's rule and dstack's standard is judged only once attempted (PP: off).
- **A driver too old for a Dante leg (#337, dstack#425). HISTORY for the gate: since #346 part 1 its driver rule is the standard's `allowed` / `min_version` / `bad` through `driver_verdict` (the VERSION is read now), its text is "… jej ovládač nie je podľa štandardu sieťových kariet (dstack) — nainštaluj <wanted>", and the quoted text and "the driver's VERSION is not read" below describe the code before it; since part 2 the SCRIPT's blocker names the standard's drivers too (above, "The script"):** on the RTL8156 that carries a Dante leg, a transmit-queue keyword its driver does NOT offer is the problem `dante_nic_driver_old` ("sieťová karta „…“ nesie Dante a jej ovládač je príliš starý: neponúka nastavenie vysielacej fronty — nainštaluj ovládač Realtek RTL8156 verzie 11.19 alebo novšej"), ONE per adapter, never one per keyword; the adapter's `wired_nics[].ok` is false and both values show `ok: false`. Why: dstack PR 179 let "not offered" pass while PP had no leg; PP then ran Dante from 18.11.2026 on Microsoft's inbox `rtucx21x64` 11.4.211.2022 (a 3 / 18 queue) with a clean gate — 6400–9700 late Dante packets in a busy minute, against 198 in a busy hour on 11.19.602.2025 at 8 / 64 (dstack, #334). A Windows update or a re-plugged adapter can put the inbox driver back. Rule: `wired::verdict` gives `Verdict::NotOffered` whenever `offered` is false, whatever the registry holds (the driver does not declare the keyword, so nothing shows it reads it: a value a newer driver left behind is no evidence of an 8 / 64 queue; not measured on 11.4.211.2022 — the every-NIC values above are written undeclared on the opposite bet, so this is the conservative reading, not a proven one); an unread value stays `Unread`; an unread keyword list stays "offered". Unchanged: an RTL8156 off the leg is not judged at all (PP before its leg: `pp_s_old_rtl8156_driver_is_not_judged_with_no_leg`), another adapter never carries the values, an offered keyword that is missing or wrong stays `wired_nic_value:<keyword>`. Script: the same state is the BLOCKER `dante_nic_driver_old` naming the keywords the driver lacks (then `Get-ProdPcRtl8156Lacking`, since part 2 `Get-ProdPcEntryLacking`; `Test-ProdPcDriverOffers` matches the list trimmed and case-blind, like the gate; the gate's text names no keyword, the script's does), and such a keyword is never planned (`Set-NetAdapterAdvancedProperty` would refuse it; writing the class key would report a success the driver ignores) — the script never installs a driver, the operator does. Rejected: reading "not offered" as a missing value (`wired_nic_value` says "najbližší deploy ju zapíše", which no deploy can do here). Fixture `scripts/tests/fixtures/prod-pc/pp-dante-old-driver.json` (written from the ticket and PP's read of 11.11.2026, NOT captured from the box); Rust `the_rtl8156_rule_is_the_setup_scripts` (since part 2 `the_setup_script_reads_the_standard_and_blocks_under_the_gates_codes`) pins the script's blocker code to the gate's; the bar's text: `e2e/health-environment.spec.ts`. Fix on a box: install Realtek's RTL8156 driver 11.19 or newer by hand, then the next deploy sets 8 / 64. The driver's VERSION is not read (only what it offers): a driver that offers both keywords and is older than 11.19 passes. Known limits (release 0.95.0 review): the SCRIPT finds the leg by an adapter named `Dante70` and its carrier as the one physical adapter that is `Up` (`Read-ProdPcDanteLeg`, `Get-ProdPcDanteCarrier`), while the gate follows the Dante output's IP; a leg under another name, or two physical adapters `Up`, makes the script silent where the gate still reports — and two enabled physical adapters are already the gate's `two_networks` problem. PP read live on 19.11.2026 with `-Plan -SaveFacts` (`C:\ProgramData\SongPlayer\diag\prod-pc-facts-20261119.json`): `dante_leg` true, driver 11.19 lists `PendingTransmits`, "nothing to change". An unread VALUE on a driver that offers nothing reads `unreadable:wired_nic` in the gate (the script reports the driver).
- The gate between deploys is `prod_env_audio_wired.rs`: `GetIfTable2` rows that are hardware, no filter module, an Ethernet interface (`Type` 6, `IF_TYPE_ETHERNET_CSMACD`, what the script's `MediaType` 802.3 is; never `PhysicalMediumType`, which a driver may leave 0), turned on (`AdminStatus` not 2: a disabled adapter keeps a row too, resolume-snv's disabled Wi-Fi reads `OperStatus` 2 `AdminStatus` 2) and present (`OperStatus` not 6 `IfOperStatusNotPresent`: a removed adapter keeps its row with no device, no class key and no MAC, resolume-snv's "Ethernet 2" / "Ethernet 3", which `Get-NetAdapter` never lists either), every 60 s with the rest of the check. Every value is dstack's standard but `PnPCapabilities` (#346; `ALWAYS` is deleted, part 2). `wired_nic_value:<keyword>` / `unreadable:wired_nic` / `unreadable:wired_nics` are problems (a keyword the SoundGrid adapter's own check judges is named there only, `soundgrid_judged`), `audio.wired_nics` on the status; the post-deploy gate fails on an empty list or an adapter not `ok`. It reads the registry, what the driver was told, never the PHY.
- **A Dante leg with the firewall off (#340, the main session's design; dstack's A/B of 19.11.2026, #340 comment 7004828183: the firewall ON is not the cause of PP's late packets):** a PC with a Dante leg — the fact `two_networks` is judged by, an enabled `type: dante` output naming an `ip` (`network::has_leg`, shared with `leg_carriers`; outputs unread = no leg, that is `unreadable:dante_outputs`) — whose firewall has EVERY profile off is the ONE problem `firewall_off_with_dante_leg` ("brána firewall je vypnutá a sieť Dante nie je filtrovaná — zapni ju podľa štandardu dstack: všetky profily zapnuté, predvolená akcia povoliť (prichádzajúce aj odchádzajúce), skupina pravidiel „dstack Dante leg“"), whatever the rules and default actions read (off, the group's Block rules filter nothing); `firewall.mode` still reads `off` (a state, not a verdict). Why: resolume-pp ran its leg with every profile off from 18.11.2026 and the gate read clean. Unchanged: no Dante leg + off = clean (the owner, 11.11.2026: a PC without Dante passes clean); a firewall partly on or unread reads exactly as before, never with the new problem. Both production PCs are on the standard (resolume-snv since 13.11., resolume-pp for good since 19.11.2026 10:14 CET) and read clean: Rust `production()` is SNV's leg on the standard, `dstacks_standard_with_a_dante_leg_holds`. The gate (`environment-gate.ts` `firewallFailures`) also fails mode `off` with a non-empty `two_networks.dante_ips` by name, even from a server that names no problem. Script: the same state is the BLOCKER `firewall_off_with_dante_leg` (`Add-ProdPcFirewallReview`, `Test-ProdPcDanteLeg`); the script NEVER switches the firewall (rejected: switching it on — dstack sets up its standard, and a wrong order of profile and rule changes cuts the remote path to the box). Known limit: the SCRIPT finds the leg by an adapter named `Dante70` (`Read-ProdPcDanteLeg`), the gate by the Dante output's IP, so a leg under another adapter name makes the script silent where the gate still reports (facts of an older capture with no `dante_leg` read as no leg too). Fixture `scripts/tests/fixtures/prod-pc/pp-dante-firewall-off.json` (NOT captured from the box); Rust `the_setup_script_blocks_a_dante_leg_with_the_firewall_off` pins the script's code to the gate's, each line matched alone (CRLF). Fix on a box: dstack's `dante-leg.ps1 -InterfaceAlias <adapter>` and every profile on, by dstack or the operator.
