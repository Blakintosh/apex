<#
  UI Automation client for a Chase-launched Apex (cargo xtask a11y, AP-CMD-51 / AP-WIN-05). It ATTACHES to a running
  process by id and never starts one: launching Apex is Chase's job (`chase launch app` on the scratch fixture).

    -Mode dump    print the tree of every top-level window of the process: type, name, patterns, flags
    -Mode check   assert the first slice: windows are named, menu items can be invoked, buttons have a pattern,
                  check boxes are named by their label; exit 1 with the failures listed
    -Mode act     -Action invoke|toggle|expand|collapse|select|setvalue  -Target <name> [-Value <text>] [-Type <ControlType>]
    -Mode menu    open the menu named -Target (Invoke), list its items with their patterns, close it (Escape)
#>
param(
    [Parameter(Mandatory)][int]$ProcessId,
    [ValidateSet('dump', 'check', 'act', 'menu')][string]$Mode = 'dump',
    [string]$Action, [string]$Target, [string]$Value, [string]$Type,
    [int]$MaxDepth = 40, [string]$Out,
    [string]$DisabledFile
)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
$AE = [System.Windows.Automation.AutomationElement]
$Scope = [System.Windows.Automation.TreeScope]
$P = [System.Windows.Automation.AutomationElement]

Add-Type @"
using System; using System.Collections.Generic; using System.Runtime.InteropServices;
public static class ProcWindows {
  delegate bool Callback(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] static extern bool EnumWindows(Callback p, IntPtr l);
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
  // The visible top-level windows of one process (the main window and an owned pop-out): found by process id,
  // never by launching anything.
  public static List<long> Of(uint pid) {
    var found = new List<long>();
    EnumWindows((h, l) => { uint p; GetWindowThreadProcessId(h, out p); if (p == pid && IsWindowVisible(h)) found.Add(h.ToInt64()); return true; }, IntPtr.Zero);
    return found;
  }
}
"@
function Get-Roots {
    # By window handle: UIA's desktop children can miss an owned pop-out window.
    @([ProcWindows]::Of([uint32]$ProcessId) | ForEach-Object { $AE::FromHandle([IntPtr]$_) } | Where-Object { $_.Current.ControlType.ProgrammaticName -eq 'ControlType.Window' })
}
function Pattern-Names($el) {
    @($el.GetSupportedPatterns() | ForEach-Object { $_.ProgrammaticName -replace 'PatternIdentifiers\.Pattern$', '' })
}
function Walk($el, $depth, $visit) {
    & $visit $el $depth
    if ($depth -ge $MaxDepth) { return }
    $child = [System.Windows.Automation.TreeWalker]::RawViewWalker.GetFirstChild($el)
    while ($child) {
        Walk $child ($depth + 1) $visit
        $child = [System.Windows.Automation.TreeWalker]::RawViewWalker.GetNextSibling($child)
    }
}
function All-Elements {
    $list = New-Object System.Collections.ArrayList
    foreach ($root in Get-Roots) { Walk $root 0 { param($e, $d) [void]$list.Add($e) } }
    $list
}
function Type-Of($el) { $el.Current.ControlType.ProgrammaticName -replace '^ControlType\.', '' }
function Find-One($name, $type) {
    foreach ($e in All-Elements) {
        if ($e.Current.Name -eq $name -and (-not $type -or (Type-Of $e) -eq $type)) { return $e }
    }
    throw "no element named '$name'" + $(if ($type) { " of type $type" })
}

$roots = Get-Roots
if ($roots.Count -eq 0) { throw "process $ProcessId has no top-level window (is it a chase-launched Apex?)" }

switch ($Mode) {
    'dump' {
        $lines = New-Object System.Collections.ArrayList
        foreach ($root in $roots) {
            Walk $root 0 {
                param($e, $d)
                $c = $e.Current
                $flags = @()
                if (-not $c.IsEnabled) { $flags += 'disabled' }
                if ($c.IsOffscreen) { $flags += 'offscreen' }
                $line = ('  ' * $d) + (Type-Of $e) + ' "' + $c.Name + '" [' + ((Pattern-Names $e) -join ',') + ']' + $(if ($flags) { ' ' + ($flags -join ' ') })
                [void]$lines.Add($line)
            }
        }
        if ($Out) { $lines | Set-Content -Encoding utf8 $Out; "wrote $($lines.Count) lines to $Out" } else { $lines }
    }
    'menu' {
        $trigger = Find-One $Target 'Button'
        $trigger.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke()
        Start-Sleep -Milliseconds 500
        $menus = @(All-Elements | Where-Object { (Type-Of $_) -eq 'Menu' })
        foreach ($m in $menus) {
            foreach ($i in $m.FindAll($Scope::Descendants, [System.Windows.Automation.Condition]::TrueCondition)) {
                if ((Type-Of $i) -eq 'MenuItem') { '{0} [{1}]' -f $i.Current.Name, ((Pattern-Names $i) -join ',') }
            }
        }

    }
    'act' {
        $e = Find-One $Target $Type
        switch ($Action) {
            'invoke' { $e.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke() }
            'toggle' { $e.GetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern).Toggle() }
            'expand' { $e.GetCurrentPattern([System.Windows.Automation.ExpandCollapsePattern]::Pattern).Expand() }
            'collapse' { $e.GetCurrentPattern([System.Windows.Automation.ExpandCollapsePattern]::Pattern).Collapse() }
            'select' { $e.GetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern).Select() }
            'setvalue' { $e.GetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern).SetValue($Value) }
            default { throw "unknown -Action '$Action'" }
        }
        "ok: $Action '$Target'"
    }
    'check' {
        $fail = New-Object System.Collections.ArrayList
        function Need($ok, $what) { if (-not $ok) { [void]$fail.Add($what) } }
        # AP-WIN-05: every top-level window has a name.
        foreach ($r in $roots) { Need ($r.Current.Name -ne '') "window (class $($r.Current.ClassName)) has no name" }
        # AP-WIN-05: the preview's own window is named too.
        try {
            if ((Get-Roots).Count -lt 2) {
                (Find-One 'Preview in its own window' 'Button').GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke()
                Start-Sleep -Milliseconds 3500
            }
            $now = Get-Roots
            Need ($now.Count -ge 2) "the preview did not open in its own window ($($now.Count) window(s))"
            foreach ($r in $now) { Need ($r.Current.Name -ne '') "window (class $($r.Current.ClassName)) has no name after the preview opened" }
        } catch { [void]$fail.Add("pop-out: $($_.Exception.Message)") }
        $els = All-Elements
        # GPUI cannot say 'disabled' to UI Automation; the harness takes the names Chase's own tree lists as disabled.
        # Until Chase lists them, the controls known to be disabled in the state a11y-open.chase leaves (nothing to undo,
        # no changes, no weapon to fire, nothing to lock); their reasons are tooltips.
        $disabled = @([string][char]0x21B6, [string][char]0x21B7, 'No changes', 'Fire', 'Reset', 'Lock the preview to what it shows now, even when you change assets')
        if ($DisabledFile -and (Test-Path $DisabledFile)) { $disabled += @(Get-Content -Encoding UTF8 $DisabledFile) }
        $actionable = 'Invoke', 'Toggle', 'ExpandCollapse', 'SelectionItem', 'Value', 'RangeValue', 'Selection', 'Scroll'
        foreach ($e in $els) {
            $t = Type-Of $e; $n = $e.Current.Name; $pat = Pattern-Names $e
            if (-not $e.Current.IsEnabled -or $n -in $disabled) { continue }
            switch ($t) {
                'Button' {
                    Need ($n -ne '') 'a Button has no name'
                    Need (($pat | Where-Object { $_ -in $actionable }).Count -gt 0) "Button '$n' has no pattern ($($pat -join ','))"
                }
                'CheckBox' {
                    Need ($n -notin 'On', 'Off', 'Mixed', 'True', 'False', '') "CheckBox is named by its state ('$n'), not its label"
                    Need ($pat -contains 'Toggle') "CheckBox '$n' has no Toggle"
                }
                'MenuItem' {
                    $isBar = $false
                    Need ($pat -contains 'Invoke' -or $pat -contains 'ExpandCollapse') "MenuItem '$n' has no Invoke ($($pat -join ','))"
                }
                'RadioButton' {
                    Need ($pat -contains 'SelectionItem' -or $pat -contains 'Invoke') "RadioButton '$n' has no SelectionItem or Invoke ($($pat -join ','))"
                }
            }
        }
        # AP-PROP-10: a number field takes a value from assistive technology, as if typed.
        $spin = $els | Where-Object { (Type-Of $_) -eq 'Spinner' -and $_.Current.IsEnabled } | Select-Object -First 1
        if (-not $spin) { [void]$fail.Add('no number field on screen to SetValue') } else {
            $name = $spin.Current.Name
            try {
                $spin.GetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern).SetValue('77')
                Start-Sleep -Milliseconds 600
                $now = (Find-One $name 'Spinner').GetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern).Current.Value
                Need ($now -eq '77') "number field '$name' after SetValue 77 reads '$now'"
            } catch { [void]$fail.Add("number field '$name' SetValue: $($_.Exception.Message)") }
        }
        # AP-CMD-51: every item of every menu-bar menu can be invoked (disabled ones say why in their name, after a dash).
        $menuItems = { @(All-Elements | Where-Object { (Type-Of $_) -eq 'MenuItem' -and $_.Current.Name -ne '' -and $_.Current.Name -notmatch ' [-\u2013\u2014] ' }) }
        foreach ($menu in 'File', 'Edit', 'View', 'Asset', 'Tools', 'Help') {
            try {
                (Find-One $menu 'Button').GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke()
                Start-Sleep -Milliseconds 500
                $items = & $menuItems
                Need ($items.Count -gt 0) "the $menu menu opened no items"
                foreach ($i in $items) { Need ((Pattern-Names $i) -contains 'Invoke') "$menu menu item '$($i.Current.Name)' has no Invoke ($((Pattern-Names $i) -join ','))" }
            } catch { [void]$fail.Add("$($menu): $($_.Exception.Message)") }
        }
        # Invoking an item does what a click does, then closes the menu (Edit is open last).
        try {
            (Find-One 'Edit' 'Button').GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke()
            Start-Sleep -Milliseconds 500
            (Find-One 'Search assets' 'MenuItem').GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke()
            Start-Sleep -Milliseconds 500
            Need (@(All-Elements | Where-Object { (Type-Of $_) -eq 'MenuItem' }).Count -eq 0) 'the menu stayed open after Invoke on an item'
        } catch { [void]$fail.Add("invoking a menu item: $($_.Exception.Message)") }
        "{0} elements, {1} windows" -f $els.Count, $roots.Count
        if ($fail.Count) { $fail | Sort-Object -Unique | ForEach-Object { "FAIL  $_" }; exit 1 }
        'a11y OK'
    }
}
