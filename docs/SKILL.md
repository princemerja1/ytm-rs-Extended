---
name: automix-documentation-export
description: Whenever a task creates or modifies Markdown documentation, include a PowerShell command in the final Documentation Deliverables Index that copies the actual files to the Windows clipboard for pasting into ChatGPT.
---

# Documentation Clipboard Export

Apply this skill to every development phase and task that creates or modifies Markdown documentation.

## Required workflow

1. Track all Markdown files created or modified by the current task, including changes already committed to Git. Use the task's starting checkpoint and task-specific change tracking; exclude unrelated pre-existing changes.
2. Verify every listed file exists. Exclude deleted and unchanged files, credentials and unrelated files.
3. In the final execution report, under **Documentation Deliverables Index**, list the exact paths of all new and updated Markdown documentation.
4. Immediately below the index, include a complete PowerShell command using the actual verified paths, not placeholders. Use this pattern:

```powershell
Set-Location -LiteralPath 'E:\Projects\CodeLab\System_tools\ytm-rs'
$files = @(
    'docs/automix/PHASE_5_REPORT.md'
    'docs/automix/PROJECT_CONTEXT.md'
)
$paths = @($files | ForEach-Object { (Get-Item -LiteralPath $_ -ErrorAction Stop).FullName })
Set-Clipboard -Path $paths
```

The paths above are illustrative only. Replace them with the complete current task-specific list. Use the actual repository location. If no Markdown files changed, state that and omit the command.

## Restrictions

- Copy actual file references to the Windows clipboard, not Markdown text or path strings as plain text.
- Do not create ZIP archives, desktop folders, temporary copies or duplicate files.
- Do not modify original documentation during export.
- Provide the command for the user to execute; do not overwrite the user's clipboard automatically.
- Preserve existing Git governance and remote push restrictions.
- Do not claim that ChatGPT accepted the files unless verified. Clipboard file pasting depends on the client/browser.

After the command, instruct the user to run it in PowerShell and press Ctrl+V in ChatGPT. Apply this reporting requirement automatically without requiring another request.
