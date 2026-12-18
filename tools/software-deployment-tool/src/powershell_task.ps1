$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
[Console]::InputEncoding = [Text.UTF8Encoding]::new($false)

try {
    $data = [Console]::In.ReadToEnd() | ConvertFrom-Json
    $secure = ConvertTo-SecureString $data.password -AsPlainText -Force
    $credential = [Management.Automation.PSCredential]::new($data.account, $secure)
    $remote = {
        param([string] $ScriptText, [int] $TimeoutSeconds)
        $program = @'
[Console]::InputEncoding = [Text.UTF8Encoding]::new($false)
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
$ProgressPreference = 'SilentlyContinue'
$Error.Clear()
$global:LASTEXITCODE = 0
try {
    & ([scriptblock]::Create([Console]::In.ReadToEnd()))
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    if ($Error.Count -ne 0) { exit 1 }
    exit 0
} catch {
    [Console]::Error.WriteLine($_.Exception.Message)
    exit 1
}
'@
        $encoded = [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($program))
        $start = [Diagnostics.ProcessStartInfo]::new()
        $start.FileName = Join-Path $PSHOME 'powershell.exe'
        $start.Arguments = '-NoLogo -NoProfile -NonInteractive -EncodedCommand ' + $encoded
        $start.UseShellExecute = $false
        $start.CreateNoWindow = $true
        $start.RedirectStandardInput = $true
        $start.RedirectStandardOutput = $true
        $start.RedirectStandardError = $true
        $start.StandardOutputEncoding = [Text.UTF8Encoding]::new($false)
        $start.StandardErrorEncoding = $start.StandardOutputEncoding
        $process = [Diagnostics.Process]::Start($start)
        try {
            $outTask = $process.StandardOutput.ReadToEndAsync()
            $errTask = $process.StandardError.ReadToEndAsync()
            $bytes = [Text.Encoding]::UTF8.GetBytes($ScriptText)
            $process.StandardInput.BaseStream.Write($bytes, 0, $bytes.Length)
            $process.StandardInput.Close()
            if (!$process.WaitForExit($TimeoutSeconds * 1000)) {
                if (!$process.HasExited) { $process.Kill() }
                $process.WaitForExit()
                throw '远程 PowerShell 已超时，脚本可能已执行部分操作。'
            }
            $output = $outTask.GetAwaiter().GetResult()
            $errors = $errTask.GetAwaiter().GetResult()
            [pscustomobject]@{
                exitCode = $process.ExitCode
                output = $output.Substring(0, [Math]::Min(12000, $output.Length))
                errorOutput = $errors.Substring(0, [Math]::Min(4000, $errors.Length))
                truncated = ($output.Length -gt 12000 -or $errors.Length -gt 4000)
            }
        } finally {
            $process.Dispose()
        }
    }
    $execution = Invoke-Command -ComputerName $data.host -Port 5985 -Authentication Kerberos -Credential $credential -ScriptBlock $remote -ArgumentList $data.script, ([int]$data.timeout)
    if ($null -eq $execution -or $null -eq $execution.exitCode) {
        throw '目标机未返回脚本退出码。'
    }
    [pscustomobject]@{
        succeeded = ($execution.exitCode -eq 0)
        exitCode = $execution.exitCode
        output = $execution.output
        errorOutput = $execution.errorOutput
        truncated = $execution.truncated
        message = ('PowerShell 退出码 ' + $execution.exitCode)
    } | ConvertTo-Json -Compress
} catch {
    [pscustomobject]@{
        succeeded = $false
        exitCode = $null
        error = $_.Exception.Message
        errorId = $_.FullyQualifiedErrorId
    } | ConvertTo-Json -Compress
}
