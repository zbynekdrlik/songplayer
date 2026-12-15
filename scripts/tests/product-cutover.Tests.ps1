# Issue 361: scripts/product-cutover.ps1, the box's cut-over from SongPlayer
# to MediaPlayer (the task, the crash dumps' key, the old install).
#
# Pester 5 under pwsh 7 on Linux (the CI job "Production PC setup (Pester +
# PSScriptAnalyzer)"). The script's functions are loaded from its syntax tree:
# nothing of the script runs at load (it registers tasks and uninstalls).

BeforeAll {
    Set-StrictMode -Version Latest
    $script:ScriptPath = Join-Path (Split-Path -Parent $PSScriptRoot) 'product-cutover.ps1'
    $tokens = $null
    $parseErrors = $null
    $ast = [System.Management.Automation.Language.Parser]::ParseFile($script:ScriptPath, [ref]$tokens, [ref]$parseErrors)
    if (@($parseErrors).Count -gt 0) { throw "product-cutover.ps1 does not parse: $($parseErrors[0])" }
    $definitions = $ast.FindAll({ param($node) $node -is [System.Management.Automation.Language.FunctionDefinitionAst] }, $false)
    foreach ($definition in $definitions) {
        . ([scriptblock]::Create($definition.Extent.Text))
    }

    $script:NewExe = 'C:\Program Files\MediaPlayer\MediaPlayer.exe'
    $script:OldExe = 'C:\Program Files\SongPlayer\SongPlayer.exe'

    # A box as the deploy finds it right after installing MediaPlayer over a
    # SongPlayer install (PP: phase 0's task, a WER key set by hand).
    function New-Facts {
        param(
            [object[]]$Tasks = @([pscustomobject]@{ Name = 'SongPlayer'; Exe = $script:OldExe }),
            [string[]]$Running = @(),
            [string[]]$Installed = @('MediaPlayer', 'SongPlayer'),
            [string[]]$InstallDirs = @('MediaPlayer', 'SongPlayer'),
            [string[]]$WerKeys = @('SongPlayer'),
            [string]$Product = 'MediaPlayer'
        )
        $legacy = Get-CutoverLegacy -Product $Product
        return [pscustomobject]@{
            Product = $Product
            Legacy = $legacy
            ProductExe = "C:\Program Files\$Product\$Product.exe"
            Tasks = $Tasks
            Running = $Running
            Installed = $Installed
            InstallDirs = $InstallDirs
            WerKeys = $WerKeys
        }
    }

    function Get-Kinds {
        param([object[]]$Steps)
        return @(@($Steps) | ForEach-Object { "$($_.Kind) $($_.Name)" })
    }
}

Describe 'The two names' {
    It 'MediaPlayer is the current name, SongPlayer the old one, and each is the other''s legacy' {
        Get-CutoverProducts | Should -Be @('MediaPlayer', 'SongPlayer')
        Get-CutoverLegacy -Product 'MediaPlayer' | Should -Be 'SongPlayer'
        Get-CutoverLegacy -Product 'SongPlayer' | Should -Be 'MediaPlayer'
    }

    It 'refuses any other name, case included' {
        { Get-CutoverLegacy -Product 'mediaplayer' } | Should -Throw '*unknown product*'
        { Get-CutoverLegacy -Product '' } | Should -Throw '*unknown product*'
        { Get-CutoverLegacy -Product 'NLPlayer' } | Should -Throw '*unknown product*'
    }

    It 'reads the product from the installer Tauri names after it' {
        Get-CutoverProductOfInstaller -Name 'MediaPlayer_0.116.0_x64-setup.exe' | Should -Be 'MediaPlayer'
        Get-CutoverProductOfInstaller -Name 'SongPlayer_0.82.0_x64-setup.exe' | Should -Be 'SongPlayer'
        { Get-CutoverProductOfInstaller -Name 'Other_1.0.0_x64-setup.exe' } | Should -Throw '*no build of*'
        { Get-CutoverProductOfInstaller -Name 'mediaplayer_1.0.0_x64-setup.exe' } | Should -Throw '*no build of*'
    }

    It 'puts each product in Program Files under its own name' {
        # Join-Path needs a drive that exists: the test's own on Linux.
        Get-CutoverExe -Product 'MediaPlayer' -ProgramFiles $TestDrive | Should -Be (Join-Path (Join-Path $TestDrive 'MediaPlayer') 'MediaPlayer.exe')
        Get-CutoverInstallDir -Product 'SongPlayer' -ProgramFiles $TestDrive | Should -Be (Join-Path $TestDrive 'SongPlayer')
    }

    It 'reads a quoted task program as the path' {
        ConvertTo-CutoverPath -Path "`"$script:NewExe`" " | Should -Be $script:NewExe
    }
}

Describe 'The cut-over plan' {
    It 'at PP after the first MediaPlayer install: copy the task, drop the old one, copy the dump key, remove the old install' {
        $plan = Get-CutoverPlan -Facts (New-Facts) -CopyTask
        @($plan.Blockers).Count | Should -Be 0
        Get-Kinds $plan.Actions | Should -Be @(
            'register_task MediaPlayer',
            'unregister_task SongPlayer',
            'copy_wer MediaPlayer',
            'remove_install SongPlayer'
        )
    }

    It 'on resolume-snv (the deploy registered MediaPlayer itself, the old task already gone): only the dump key and the old install' {
        $facts = New-Facts -Tasks @([pscustomobject]@{ Name = 'MediaPlayer'; Exe = $script:NewExe })
        $plan = Get-CutoverPlan -Facts $facts
        @($plan.Blockers).Count | Should -Be 0
        Get-Kinds $plan.Actions | Should -Be @('copy_wer MediaPlayer', 'remove_install SongPlayer')
    }

    It 'a second deploy plans nothing (the cut-over is done)' {
        $facts = New-Facts -Tasks @([pscustomobject]@{ Name = 'MediaPlayer'; Exe = "`"$script:NewExe`"" }) -Installed @('MediaPlayer') -InstallDirs @('MediaPlayer') -WerKeys @('SongPlayer', 'MediaPlayer')
        foreach ($copy in @($true, $false)) {
            $plan = Get-CutoverPlan -Facts $facts -CopyTask:$copy
            @($plan.Blockers).Count | Should -Be 0
            @($plan.Actions).Count | Should -Be 0
        }
    }

    It 'a box with no dump key gets none' {
        $plan = Get-CutoverPlan -Facts (New-Facts -WerKeys @()) -CopyTask
        Get-Kinds $plan.Actions | Should -Not -Contain 'copy_wer MediaPlayer'
    }

    It 'the task is copied only with -CopyTask: without it a missing task blocks' {
        $plan = Get-CutoverPlan -Facts (New-Facts)
        Get-Kinds $plan.Blockers | Should -Be @('no_task MediaPlayer')
        @($plan.Actions).Count | Should -Be 0
    }

    It 'no task of either name blocks: nothing to copy it from' {
        $plan = Get-CutoverPlan -Facts (New-Facts -Tasks @()) -CopyTask
        Get-Kinds $plan.Blockers | Should -Be @('no_task MediaPlayer')
        @($plan.Actions).Count | Should -Be 0
    }

    It 'a running app blocks everything, either name' {
        foreach ($name in @('MediaPlayer', 'SongPlayer')) {
            $plan = Get-CutoverPlan -Facts (New-Facts -Running @($name)) -CopyTask
            Get-Kinds $plan.Blockers | Should -Be @("running $name")
            @($plan.Actions).Count | Should -Be 0
        }
    }

    It 'an install that did not take blocks: the old app stays to start' {
        $plan = Get-CutoverPlan -Facts (New-Facts -Installed @('SongPlayer')) -CopyTask
        Get-Kinds $plan.Blockers | Should -Be @('not_installed MediaPlayer')
        @($plan.Actions).Count | Should -Be 0
    }

    It 'a task of the new name that runs another program blocks' {
        $facts = New-Facts -Tasks @(
            [pscustomobject]@{ Name = 'MediaPlayer'; Exe = $script:OldExe },
            [pscustomobject]@{ Name = 'SongPlayer'; Exe = $script:OldExe }
        )
        $plan = Get-CutoverPlan -Facts $facts -CopyTask
        Get-Kinds $plan.Blockers | Should -Be @('task_elsewhere MediaPlayer')
        @($plan.Actions).Count | Should -Be 0
    }

    It 'the program is compared case-blind, as Windows does' {
        $facts = New-Facts -Tasks @([pscustomobject]@{ Name = 'MediaPlayer'; Exe = $script:NewExe.ToLowerInvariant() }) -Installed @('MediaPlayer') -InstallDirs @('MediaPlayer') -WerKeys @()
        $plan = Get-CutoverPlan -Facts $facts
        @($plan.Blockers).Count | Should -Be 0
    }

    It 'two tasks of one name block' {
        $facts = New-Facts -Tasks @(
            [pscustomobject]@{ Name = 'SongPlayer'; Exe = $script:OldExe },
            [pscustomobject]@{ Name = 'SongPlayer'; Exe = $script:OldExe }
        )
        $plan = Get-CutoverPlan -Facts $facts -CopyTask
        Get-Kinds $plan.Blockers | Should -Be @('task_twice SongPlayer')
        @($plan.Actions).Count | Should -Be 0
    }

    It 'a leftover old install dir with no exe (an earlier run removed the app, not the dir) is removed' {
        $facts = New-Facts -Tasks @([pscustomobject]@{ Name = 'MediaPlayer'; Exe = $script:NewExe }) -Installed @('MediaPlayer') -WerKeys @()
        $plan = Get-CutoverPlan -Facts $facts
        Get-Kinds $plan.Actions | Should -Be @('remove_install SongPlayer')
    }

    It 'a rollback to a SongPlayer build runs the same cut-over the other way' {
        $facts = New-Facts -Product 'SongPlayer' -Tasks @([pscustomobject]@{ Name = 'MediaPlayer'; Exe = $script:NewExe }) -WerKeys @('SongPlayer', 'MediaPlayer')
        $plan = Get-CutoverPlan -Facts $facts -CopyTask
        @($plan.Blockers).Count | Should -Be 0
        Get-Kinds $plan.Actions | Should -Be @(
            'register_task SongPlayer',
            'unregister_task MediaPlayer',
            'remove_install MediaPlayer'
        )
    }
}

Describe 'The crash-dump key copy' {
    # Review of #361: under Set-StrictMode -Version Latest a value the key
    # lacks threw on its read-back line, so the old install was never removed.
    It 'copies a key that holds only DumpFolder, and names the values it lacks' {
        Mock Copy-Item {}
        Mock Get-ItemProperty { [pscustomobject]@{ DumpFolder = 'C:\ProgramData\SongPlayer\dumps' } }
        Mock Write-Host {}
        { Copy-CutoverWerKey -From 'SongPlayer' -To 'MediaPlayer' } | Should -Not -Throw
        Should -Invoke Copy-Item -Times 1 -Exactly
        Should -Invoke Write-Host -Times 1 -Exactly -ParameterFilter { "$Object" -match 'DumpFolder=C:\\ProgramData\\SongPlayer\\dumps DumpType=\(unset\) DumpCount=\(unset\)' }
    }
}

Describe 'Plan only (-Plan): read, print, change nothing' {
    BeforeEach {
        Mock Test-CutoverWindows { $true }
        Mock Invoke-CutoverStep {}
        Mock Write-Host {}
    }

    It 'prints the actions of a box to cut over and changes nothing, exit 0' {
        Mock Read-CutoverFacts { New-Facts }
        Invoke-ProductCutover -Product 'MediaPlayer' -CopyTask -Plan | Should -Be 0
        Should -Invoke Invoke-CutoverStep -Times 0 -Exactly
        Should -Invoke Write-Host -ParameterFilter { "$Object" -match 'would register_task MediaPlayer' }
        Should -Invoke Write-Host -ParameterFilter { "$Object" -match 'would remove_install SongPlayer' }
    }

    It 'prints the blockers too and still exits 0 (the runner has no app)' {
        Mock Read-CutoverFacts { New-Facts -Tasks @() -Installed @() -InstallDirs @() -WerKeys @() }
        Invoke-ProductCutover -Product 'MediaPlayer' -Plan | Should -Be 0
        Should -Invoke Invoke-CutoverStep -Times 0 -Exactly
        Should -Invoke Write-Host -ParameterFilter { "$Object" -match 'BLOCKED not_installed MediaPlayer' }
    }

    It 'without -Plan a blocker fails and nothing runs' {
        Mock Read-CutoverFacts { New-Facts -Running @('SongPlayer') }
        Invoke-ProductCutover -Product 'MediaPlayer' -CopyTask | Should -Be 1
        Should -Invoke Invoke-CutoverStep -Times 0 -Exactly
    }
}

Describe 'The removal of the old install' {
    It 'refuses a dir that is no name of the app' {
        { Remove-CutoverInstall -Name 'Resolume Arena' -ProgramFiles $TestDrive } | Should -Throw '*not a name of the app*'
        { Remove-CutoverInstall -Name '..' -ProgramFiles $TestDrive } | Should -Throw '*not a name of the app*'
    }
}

Describe 'The script' {
    It 'is ASCII (Windows PowerShell 5.1 reads it as cp1252)' {
        $bytes = [System.IO.File]::ReadAllBytes($script:ScriptPath)
        @($bytes | Where-Object { $_ -gt 127 }).Count | Should -Be 0
    }

    It 'off Windows does nothing and exits 3' {
        $pwsh = (Get-Process -Id $PID).Path
        & $pwsh -NoProfile -NonInteractive -File $script:ScriptPath -Product MediaPlayer | Out-Null
        $LASTEXITCODE | Should -Be 3
    }
}
