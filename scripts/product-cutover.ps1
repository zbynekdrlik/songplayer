# The product's cut-over on a box: SongPlayer -> MediaPlayer (issue 361)
#
# The app was renamed: its exe, its installer and its Windows scheduled task
# are MediaPlayer. Tauri's NSIS installer keys its install dir and its
# uninstall entry by the product name, so the MediaPlayer installer installs
# BESIDE an old SongPlayer install (C:\Program Files\MediaPlayer), never over
# it. Both deploys (ci.yml for resolume-snv, deploy-pp.yml for resolume-pp)
# run this script after the install, while the app is stopped, to carry the
# box across:
#
#   1. -CopyTask (PP, whose task phase 0 made by hand): no task named after
#      the installed product yet -> register it from the other product's
#      task with every setting kept (principal: user, logon type, run level;
#      triggers; settings; description); only the action points at the new
#      exe. ci.yml registers resolume-snv's task itself, before this runs.
#   2. the other product's task is unregistered by its exact name;
#   3. Windows Error Reporting's LocalDumps key of the other product's exe
#      (crash-diagnostics.md) is copied to the installed product's exe;
#   4. the other product's install is removed: its own uninstall.exe /S (in
#      place, waited for), then its leftover install dir (the deploy's dist,
#      the uninstaller itself), C:\Program Files\<name> exactly. The data
#      dir C:\ProgramData\SongPlayer is never touched.
#
# The plan (Get-CutoverPlan) is pure and Pester-tested; nothing destructive
# runs while either product runs, while the installed product's exe is
# missing, or while its task points elsewhere. A second run plans nothing.
# -Product SongPlayer runs it the other way (a dispatched rollback to a
# build from before the rename).
#
# ASCII only: Windows PowerShell 5.1 reads a script without a BOM as cp1252.
# Usage: powershell.exe -NoProfile -ExecutionPolicy Bypass -File product-cutover.ps1 -Product MediaPlayer [-CopyTask] [-Plan]
# -Plan reads the box and prints what a run would do (blockers included),
# changes nothing and exits 0 (CI's Windows job runs it on the runner).
# Exit: 0 done (or nothing to do, or -Plan), 1 failed or blocked, 3 not Windows.

param(
    [string]$Product = '',
    [switch]$CopyTask,
    [switch]$Plan
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

# The two names the app has had. The first is the current one.
function Get-CutoverProducts {
    return @('MediaPlayer', 'SongPlayer')
}

# The other name of the app: the one this cut-over moves away from.
function Get-CutoverLegacy {
    param([string]$Product)
    $names = Get-CutoverProducts
    if ($names -cnotcontains $Product) {
        throw "unknown product '$Product' (expected one of: $($names -join ', '))"
    }
    return @($names | Where-Object { $_ -cne $Product })[0]
}

# The product an installer installs, from its file name
# (<productName>_<version>_x64-setup.exe, Tauri's NSIS bundle).
function Get-CutoverProductOfInstaller {
    param([string]$Name)
    $product = ($Name -split '_')[0]
    if ((Get-CutoverProducts) -cnotcontains $product) {
        throw "the installer '$Name' is no build of $((Get-CutoverProducts) -join ' or ')"
    }
    return $product
}

# A product's install dir and exe under Program Files.
function Get-CutoverInstallDir {
    param([string]$Product, [string]$ProgramFiles)
    return (Join-Path $ProgramFiles $Product)
}

function Get-CutoverExe {
    param([string]$Product, [string]$ProgramFiles)
    return (Join-Path (Get-CutoverInstallDir -Product $Product -ProgramFiles $ProgramFiles) "$Product.exe")
}

# An action's program as Task Scheduler keeps it (it may be quoted).
function ConvertTo-CutoverPath {
    param([string]$Path)
    return ([string]$Path).Trim().Trim('"')
}

function New-CutoverStep {
    param([string]$Kind, [string]$Name, [string]$Why)
    return [pscustomobject]@{ Kind = $Kind; Name = $Name; Why = $Why }
}

# The pure plan. $Facts: Product, Legacy, ProductExe, Tasks (Name, Exe),
# Running (product names with a process), Installed (product names whose
# exe is in their install dir), InstallDirs (product names whose install
# dir exists), WerKeys (product names with a LocalDumps key). Blockers stop
# every action: nothing is half done on a box in an unknown state.
function Get-CutoverPlan {
    param([object]$Facts, [switch]$CopyTask)
    $product = [string]$Facts.Product
    $legacy = [string]$Facts.Legacy
    $tasks = @($Facts.Tasks)
    $productTask = @($tasks | Where-Object { $_.Name -ceq $product })
    $legacyTask = @($tasks | Where-Object { $_.Name -ceq $legacy })
    $blockers = New-Object System.Collections.Generic.List[object]
    $actions = New-Object System.Collections.Generic.List[object]

    foreach ($name in @($Facts.Running)) {
        $blockers.Add((New-CutoverStep 'running' $name "$name is running - the cut-over runs only while the app is stopped"))
    }
    if (@($Facts.Installed) -cnotcontains $product) {
        $blockers.Add((New-CutoverStep 'not_installed' $product "$($Facts.ProductExe) is not there - the install did not take"))
    }
    foreach ($name in @($product, $legacy)) {
        if (@($tasks | Where-Object { $_.Name -ceq $name }).Count -gt 1) {
            $blockers.Add((New-CutoverStep 'task_twice' $name "more than one scheduled task is named $name"))
        }
    }
    if ($productTask.Count -eq 0) {
        if (-not $CopyTask) {
            $blockers.Add((New-CutoverStep 'no_task' $product "no scheduled task $product - register it before the cut-over"))
        } elseif ($legacyTask.Count -eq 0) {
            $blockers.Add((New-CutoverStep 'no_task' $product "neither a scheduled task $product nor $legacy to copy it from"))
        } else {
            $actions.Add((New-CutoverStep 'register_task' $product "a copy of the task $legacy, its action $($Facts.ProductExe)"))
        }
    } elseif ((ConvertTo-CutoverPath $productTask[0].Exe) -ine [string]$Facts.ProductExe) {
        $blockers.Add((New-CutoverStep 'task_elsewhere' $product "the task $product runs '$($productTask[0].Exe)', not $($Facts.ProductExe)"))
    }
    if ($legacyTask.Count -gt 0) {
        $actions.Add((New-CutoverStep 'unregister_task' $legacy "the task of the old name"))
    }
    if ((@($Facts.WerKeys) -ccontains $legacy) -and (@($Facts.WerKeys) -cnotcontains $product)) {
        $actions.Add((New-CutoverStep 'copy_wer' $product "LocalDumps\$legacy.exe -> LocalDumps\$product.exe"))
    }
    if (@($Facts.InstallDirs) -ccontains $legacy) {
        $actions.Add((New-CutoverStep 'remove_install' $legacy "the install of the old name"))
    }
    if ($blockers.Count -gt 0) {
        return [pscustomobject]@{ Actions = @(); Blockers = $blockers.ToArray() }
    }
    return [pscustomobject]@{ Actions = $actions.ToArray(); Blockers = @() }
}

# ---------------------------------------------------------------------------
# Windows glue
# ---------------------------------------------------------------------------
function Get-CutoverProgramFiles {
    # A 32-bit host would read Program Files (x86): the app is 64-bit.
    if ($env:ProgramW6432) { return $env:ProgramW6432 }
    return $env:ProgramFiles
}

function Get-CutoverWerKey {
    param([string]$Product)
    return "HKLM:\SOFTWARE\Microsoft\Windows\Windows Error Reporting\LocalDumps\$Product.exe"
}

function Read-CutoverFacts {
    param([string]$Product)
    $legacy = Get-CutoverLegacy -Product $Product
    $programFiles = Get-CutoverProgramFiles
    $tasks = New-Object System.Collections.Generic.List[object]
    $running = New-Object System.Collections.Generic.List[string]
    $installed = New-Object System.Collections.Generic.List[string]
    $dirs = New-Object System.Collections.Generic.List[string]
    $wer = New-Object System.Collections.Generic.List[string]
    foreach ($name in @($Product, $legacy)) {
        foreach ($task in @(Get-ScheduledTask -TaskName $name -ErrorAction SilentlyContinue)) {
            $exe = ''
            $actions = @($task.Actions)
            if ($actions.Count -gt 0) { $exe = ConvertTo-CutoverPath $actions[0].Execute }
            $tasks.Add([pscustomobject]@{ Name = [string]$task.TaskName; Path = [string]$task.TaskPath; Exe = $exe })
        }
        if (@(Get-Process -Name $name -ErrorAction SilentlyContinue).Count -gt 0) { $running.Add($name) }
        if (Test-Path -LiteralPath (Get-CutoverExe -Product $name -ProgramFiles $programFiles)) { $installed.Add($name) }
        if (Test-Path -LiteralPath (Get-CutoverInstallDir -Product $name -ProgramFiles $programFiles)) { $dirs.Add($name) }
        if (Test-Path -LiteralPath (Get-CutoverWerKey -Product $name)) { $wer.Add($name) }
    }
    return [pscustomobject]@{
        Product = $Product
        Legacy = $legacy
        ProductExe = (Get-CutoverExe -Product $Product -ProgramFiles $programFiles)
        Tasks = $tasks.ToArray()
        Running = $running.ToArray()
        Installed = $installed.ToArray()
        InstallDirs = $dirs.ToArray()
        WerKeys = $wer.ToArray()
    }
}

# The installed product's task: the other name's task with every setting
# kept, its one action pointing at the new exe (its arguments kept).
function Register-CutoverTask {
    param([string]$Product, [string]$From, [string]$Exe)
    $source = @(Get-ScheduledTask -TaskName $From -ErrorAction Stop)
    if ($source.Count -ne 1) { throw "expected one task $From, found $($source.Count)" }
    $source = $source[0]
    $sourceActions = @($source.Actions)
    if ($sourceActions.Count -ne 1) { throw "the task $From has $($sourceActions.Count) actions, expected 1" }
    $actionArgs = @{ Execute = $Exe; WorkingDirectory = (Split-Path -Parent $Exe) }
    if ($sourceActions[0].Arguments) { $actionArgs.Argument = [string]$sourceActions[0].Arguments }
    $action = New-ScheduledTaskAction @actionArgs
    $register = @{
        TaskName = $Product
        TaskPath = $source.TaskPath
        Action = $action
        Principal = $source.Principal
        Settings = $source.Settings
    }
    if (@($source.Triggers).Count -gt 0) { $register.Trigger = @($source.Triggers) }
    if ($source.Description) { $register.Description = [string]$source.Description }
    Register-ScheduledTask @register | Out-Null
    $made = Get-ScheduledTask -TaskName $Product -TaskPath $source.TaskPath -ErrorAction Stop
    Write-Host "product-cutover:   task $Product runs $(@($made.Actions)[0].Execute) as $($made.Principal.UserId) ($($made.Principal.LogonType), $($made.Principal.RunLevel)), $(@($made.Triggers).Count) trigger(s), copied from $From"
}

function Unregister-CutoverTask {
    param([string]$Name)
    foreach ($task in @(Get-ScheduledTask -TaskName $Name -ErrorAction SilentlyContinue)) {
        Unregister-ScheduledTask -TaskName $task.TaskName -TaskPath $task.TaskPath -Confirm:$false -ErrorAction Stop
    }
}

# A value of a registry key read back, or '(unset)': under StrictMode a
# missing property throws (a key may hold DumpFolder alone, #361 review).
function Get-CutoverValue {
    param([object]$Values, [string]$Name)
    $property = $Values.PSObject.Properties[$Name]
    if ($null -eq $property) { return '(unset)' }
    return [string]$property.Value
}

function Copy-CutoverWerKey {
    param([string]$From, [string]$To)
    Copy-Item -LiteralPath (Get-CutoverWerKey -Product $From) -Destination (Get-CutoverWerKey -Product $To) -ErrorAction Stop
    $values = Get-ItemProperty -LiteralPath (Get-CutoverWerKey -Product $To) -ErrorAction Stop
    $shown = @('DumpFolder', 'DumpType', 'DumpCount') | ForEach-Object { "$_=$(Get-CutoverValue -Values $values -Name $_)" }
    Write-Host "product-cutover:   LocalDumps\$To.exe: $($shown -join ' ')"
}

# The other name's install: its own uninstaller, then its dir. Exactly
# Program Files\<one of the two names>, nothing else.
function Remove-CutoverInstall {
    param([string]$Name, [string]$ProgramFiles)
    if ((Get-CutoverProducts) -cnotcontains $Name) { throw "refusing to remove '$Name': not a name of the app" }
    $dir = Get-CutoverInstallDir -Product $Name -ProgramFiles $ProgramFiles
    $exe = Get-CutoverExe -Product $Name -ProgramFiles $ProgramFiles
    if (@(Get-Process -Name $Name -ErrorAction SilentlyContinue).Count -gt 0) { throw "$Name is running - not removing its install" }
    $uninstaller = Join-Path $dir 'uninstall.exe'
    if (Test-Path -LiteralPath $uninstaller) {
        # _?= runs the uninstaller in place, so -Wait waits for the real
        # work (NSIS otherwise copies itself to %TEMP% and returns at once);
        # it must be the last argument, unquoted.
        $p = Start-Process -FilePath $uninstaller -ArgumentList "/S _?=$dir" -Wait -PassThru
        if ($p.ExitCode -ne 0) { throw "$uninstaller exited $($p.ExitCode)" }
        Write-Host "product-cutover:   $uninstaller /S exited 0"
    }
    if (Test-Path -LiteralPath $exe) { throw "$exe is still there after its uninstaller" }
    Remove-Item -LiteralPath $dir -Recurse -Force -ErrorAction Stop
    if (Test-Path -LiteralPath $dir) { throw "$dir is still there" }
    Write-Host "product-cutover:   $dir removed"
}

function Invoke-CutoverStep {
    param([object]$Step, [object]$Facts)
    switch ($Step.Kind) {
        'register_task' { Register-CutoverTask -Product $Facts.Product -From $Facts.Legacy -Exe $Facts.ProductExe }
        'unregister_task' { Unregister-CutoverTask -Name $Step.Name }
        'copy_wer' { Copy-CutoverWerKey -From $Facts.Legacy -To $Facts.Product }
        'remove_install' { Remove-CutoverInstall -Name $Step.Name -ProgramFiles (Get-CutoverProgramFiles) }
        default { throw "unknown step $($Step.Kind)" }
    }
}

function Test-CutoverWindows {
    return ([System.Environment]::OSVersion.Platform -eq [System.PlatformID]::Win32NT)
}

function Invoke-ProductCutover {
    param([string]$Product, [switch]$CopyTask, [switch]$Plan)
    try {
        if (-not (Test-CutoverWindows)) {
            Write-Host 'product-cutover: not Windows - nothing to do'
            return 3
        }
        $facts = Read-CutoverFacts -Product $Product
        $planned = Get-CutoverPlan -Facts $facts -CopyTask:$CopyTask
        Write-Host "product-cutover: $($facts.Product) (from $($facts.Legacy)) on $env:COMPUTERNAME - tasks: $((@($facts.Tasks) | ForEach-Object { "$($_.Name)=$($_.Exe)" }) -join ', '); installed: $(@($facts.Installed) -join ', ')"
        foreach ($blocker in @($planned.Blockers)) {
            Write-Host "product-cutover: BLOCKED $($blocker.Kind) $($blocker.Name): $($blocker.Why)"
        }
        if ($Plan) {
            # With a blocker, the steps as if the app were installed and
            # stopped, so a runner with no app still shows them.
            $steps = @($planned.Actions)
            if (@($planned.Blockers).Count -gt 0) {
                $asIf = [pscustomobject]@{
                    Product = $facts.Product; Legacy = $facts.Legacy; ProductExe = $facts.ProductExe
                    Tasks = $facts.Tasks; Running = @(); Installed = @($facts.Product); InstallDirs = $facts.InstallDirs; WerKeys = $facts.WerKeys
                }
                $asIfPlan = Get-CutoverPlan -Facts $asIf -CopyTask:$CopyTask
                $steps = @($asIfPlan.Actions)
            }
            foreach ($step in $steps) {
                Write-Host "product-cutover: would $($step.Kind) $($step.Name) - $($step.Why)"
            }
            Write-Host "product-cutover: -Plan - nothing changed ($(@($planned.Blockers).Count) blocker(s), $($steps.Count) step(s))"
            return 0
        }
        if (@($planned.Blockers).Count -gt 0) { return 1 }
        if (@($planned.Actions).Count -eq 0) {
            Write-Host 'product-cutover: nothing to do'
            return 0
        }
        foreach ($step in @($planned.Actions)) {
            Write-Host "product-cutover: $($step.Kind) $($step.Name) - $($step.Why)"
            Invoke-CutoverStep -Step $step -Facts $facts
        }
        $after = Get-CutoverPlan -Facts (Read-CutoverFacts -Product $Product) -CopyTask:$CopyTask
        $left = @($after.Blockers) + @($after.Actions)
        if ($left.Count -gt 0) {
            Write-Host "product-cutover: FAILED - still planned after the cut-over: $(($left | ForEach-Object { "$($_.Kind) $($_.Name)" }) -join ', ')"
            return 1
        }
        Write-Host "product-cutover: done - $($facts.Product) is the app on $env:COMPUTERNAME"
        return 0
    } catch {
        Write-Host "product-cutover: FAILED - $($_.Exception.Message)"
        return 1
    }
}

# ---------------------------------------------------------------------------
# Main
# ---------------------------------------------------------------------------
$exitCode = [int](@(Invoke-ProductCutover -Product $Product -CopyTask:$CopyTask -Plan:$Plan)[-1])
$scriptFile = Get-Variable -Name PSCommandPath -ValueOnly -ErrorAction SilentlyContinue
if ($scriptFile) { exit $exitCode }
$global:LASTEXITCODE = $exitCode
