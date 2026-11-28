#requires -version 5.1
<#
  Diagnostico do Youtube Downloader (v2.1.x) para maquina onde a analise trava.
  Nao instala nada, nao altera nada: so le estado, roda o yt-dlp embutido com
  teto de tempo e grava um relatorio unico para enviar.

  Uso:  powershell -ExecutionPolicy Bypass -File .\diag-youtube.ps1
        (ou botao direito -> Executar com PowerShell)

  Opcional (quando o app nao esta instalado e voce tem a pasta bin a mao):
        powershell -ExecutionPolicy Bypass -File .\diag-youtube.ps1 -BinDir "C:\caminho\bin"

  Saida: ytdl-diag-<data>.txt na sua Area de Trabalho.
#>
param([string]$BinDir = '')

$ErrorActionPreference = 'Continue'
$URL_VIDEO = 'https://www.youtube.com/watch?v=EoaYRmIGYb8'
$out = Join-Path ([Environment]::GetFolderPath('Desktop')) ("ytdl-diag-" + (Get-Date -Format 'yyyyMMdd-HHmmss') + ".txt")
$lines = New-Object System.Collections.Generic.List[string]

function Add([string]$text) { $lines.Add($text); Write-Host $text }
function Section([string]$title) { Add ''; Add ('=' * 70); Add $title; Add ('=' * 70) }

function Invoke-Capped {
    # Roda um exe com teto de tempo; devolve objetos com Saida/Erro/Segundos/Travou.
    param([string]$Exe, [string[]]$Arguments, [int]$TimeoutSeconds = 150)
    $stdout = New-Object System.IO.FileInfo ([IO.Path]::GetTempFileName())
    $stderr = New-Object System.IO.FileInfo ([IO.Path]::GetTempFileName())
    $sw = [Diagnostics.Stopwatch]::StartNew()
    try {
        $p = Start-Process -FilePath $Exe -ArgumentList $Arguments -NoNewWindow -PassThru `
            -RedirectStandardOutput $stdout.FullName -RedirectStandardError $stderr.FullName
        $travou = -not $p.WaitForExit($TimeoutSeconds * 1000)
        if ($travou) { try { $p.Kill() } catch {} }
        if (-not $travou) { $p.WaitForExit() }
        $sw.Stop()
        try { $p.Refresh() } catch {}
        $o = if (Test-Path $stdout.FullName) { Get-Content $stdout.FullName -Raw } else { '' }
        $e = if (Test-Path $stderr.FullName) { Get-Content $stderr.FullName -Raw } else { '' }
        return [pscustomobject]@{
            Saida = $o; Erro = $e; Segundos = [int]$sw.Elapsed.TotalSeconds; Travou = $travou
            Codigo = if ($travou) { 'KILLED' } else { $p.ExitCode }
        }
    } finally {
        Remove-Item $stdout.FullName, $stderr.FullName -Force -ErrorAction SilentlyContinue
    }
}

Add "Diagnostico Youtube Downloader - $(Get-Date -Format 'dd-MM-yyyy HH:mm:ss')"

Section '1. Sistema'
Add "Maquina: $env:COMPUTERNAME   Usuario: $env:USERNAME"
try {
    $os = Get-CimInstance Win32_OperatingSystem
    Add ("Windows: " + $os.Caption + " build " + $os.BuildNumber + " " + $os.OSArchitecture)
} catch { Add "Windows: (falha ao consultar)" }
Add "PowerShell: $($PSVersionTable.PSVersion)"
try { Add ("IPv4 locais: " + ((Get-NetIPAddress -AddressFamily IPv4 -ErrorAction Stop | Where-Object IPAddress -ne '127.0.0.1' | ForEach-Object IPAddress) -join ', ')) } catch {}
Add "Culture: $([Globalization.CultureInfo]::CurrentCulture.Name)  Data UTC offset: $([TimeZoneInfo]::Local.BaseUtcOffset)"

Section '2. Aplicativo instalado'
$candidatos = @(
    (Join-Path $env:LOCALAPPDATA 'Programs'),
    $env:ProgramFiles,
    ${env:ProgramFiles(x86)}
) | Where-Object { $_ -and (Test-Path $_) }
$exe = $null
foreach ($raiz in $candidatos) {
    $exe = Get-ChildItem $raiz -Recurse -Depth 3 -Filter 'youtube-downloader.exe' -ErrorAction SilentlyContinue |
        Sort-Object LastWriteTime -Descending | Select-Object -First 1
    if ($exe) { break }
}
if (-not $exe) {
    Add 'NAO ENCONTRADO youtube-downloader.exe em LOCALAPPDATA\Programs nem em Program Files.'
} else {
    Add "Exe: $($exe.FullName)"
    Add "Versao do arquivo: $($exe.VersionInfo.FileVersion)  |  Escrito em: $($exe.LastWriteTime)"
    $dirs = @($exe.DirectoryName, (Join-Path $exe.DirectoryName '_up_\bin'),
              (Join-Path $exe.DirectoryName 'resources\bin'), (Join-Path $exe.DirectoryName 'bin'))
    foreach ($d in $dirs) {
        if (Test-Path $d) {
            Add ''
            Add "Conteudo de $d"
            Get-ChildItem $d -ErrorAction SilentlyContinue |
                ForEach-Object { Add ("  {0,-22} {1,12} bytes  {2}" -f $_.Name, $_.Length, $_.LastWriteTime) }
        }
    }
}

$bin = $null
if ($BinDir -and (Test-Path (Join-Path $BinDir 'yt-dlp.exe'))) { $bin = $BinDir }
if (-not $bin -and $exe) {
    foreach ($d in @((Join-Path $exe.DirectoryName '_up_\bin'), (Join-Path $exe.DirectoryName 'resources\bin'), (Join-Path $exe.DirectoryName 'bin'), $exe.DirectoryName)) {
        if (Test-Path (Join-Path $d 'yt-dlp.exe')) { $bin = $d; break }
    }
}
if (-not $bin) {
    $solto = Get-ChildItem $env:USERPROFILE -Recurse -Depth 3 -Filter 'yt-dlp.exe' -ErrorAction SilentlyContinue |
        Sort-Object LastWriteTime -Descending | Select-Object -First 1
    if ($solto) { $bin = $solto.DirectoryName }
}
if ($bin) { Add ''; Add "Diretorio dos binarios usados no teste: $bin" }

Section '3. Estado salvo do app'
$appData = Join-Path $env:LOCALAPPDATA 'com.siriux.youtubedownloader'
if (-not (Test-Path $appData)) {
    Add "Sem pasta de dados: $appData (app nunca rodou com esse usuario?)"
} else {
    foreach ($f in 'settings.json', 'history.json') {
        $p = Join-Path $appData $f
        Add ''
        Add "--- $f"
        if (Test-Path $p) { Add (Get-Content $p -Raw) } else { Add '(nao existe)' }
    }
    $ident = Join-Path $appData 'yt-identity'
    Add ''
    Add '--- yt-identity (cookies anonimos)'
    if (Test-Path $ident) {
        Get-ChildItem $ident | ForEach-Object { Add ("  {0,-28} {1,8} bytes  {2}" -f $_.Name, $_.Length, $_.LastWriteTime) }
        $ij = Join-Path $ident 'identity.json'
        if (Test-Path $ij) { Add '  identity.json: ' + (Get-Content $ij -Raw) }
    } else { Add '(nao existe)' }
    $logs = Join-Path $appData 'logs'
    Add ''
    Add "--- logs do app ($logs)"
    if (Test-Path $logs) { Get-ChildItem $logs | ForEach-Object { Add ("  {0} {1} bytes {2}" -f $_.Name, $_.Length, $_.LastWriteTime) } } else { Add '(ainda sem logs - versao anterior a 2.1.1)' }
}

Section '4. Processos do app AGORA (rode tambem com o app travado em "Analisando...")'
$procs = Get-Process youtube-downloader, yt-dlp, curl, node, ffmpeg -ErrorAction SilentlyContinue
if (-not $procs) {
    Add 'Nenhum processo do app/yt-dlp/curl/node em execucao neste instante.'
} else {
    foreach ($p in $procs) {
        $cmd = ''
        try { $cmd = (Get-CimInstance Win32_Process -Filter "ProcessId=$($p.Id)" -ErrorAction Stop).CommandLine } catch {}
        Add ("  PID {0,-7} {1,-22} CPU {2,8:N1}s  inicio {3}" -f $p.Id, $p.ProcessName, $p.CPU, $p.StartTime)
        if ($cmd) { Add ("           cmd: " + $cmd) }
    }
}

Section '5. Node.js externo (dependencia opcional)'
$node = Get-Command node -ErrorAction SilentlyContinue
if ($node) {
    Add "node: $($node.Source)"
    $v = Invoke-Capped -Exe $node.Source -Arguments @('--version') -TimeoutSeconds 20
    Add "node --version -> $($v.Saida.Trim()) (exit $($v.Codigo), $($v.Segundos)s, travou=$($v.Travou))"
} else { Add 'node nao esta no PATH (o app usa o quickjs embutido; isso e OK)' }

Section '6. Rede / DNS'
foreach ($h in 'www.youtube.com', 'manifest.googlevideo.com', 'github.com') {
    try {
        $dns = (Resolve-DnsName $h -Type A -ErrorAction Stop | Where-Object IPAddress | Select-Object -First 3 | ForEach-Object IPAddress) -join ', '
        Add "DNS $h -> $dns"
    } catch { Add "DNS $h -> FALHOU: $($_.Exception.Message)" }
    try {
        $tcp = Test-NetConnection -ComputerName $h -Port 443 -InformationLevel Quiet -WarningAction SilentlyContinue
        Add "TCP ${h}:443 -> $tcp"
    } catch { Add "TCP ${h}:443 -> erro: $($_.Exception.Message)" }
}
Add ''
$winhttp = (netsh winhttp show proxy) -join ' '
Add "WinHTTP: $winhttp"
Add "Variaveis de proxy: HTTP_PROXY=$env:HTTP_PROXY HTTPS_PROXY=$env:HTTPS_PROXY ALL_PROXY=$env:ALL_PROXY NO_PROXY=$env:NO_PROXY"
try {
    $ie = Get-ItemProperty 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Internet Settings' -ErrorAction Stop
    Add "WinINET: ProxyEnable=$($ie.ProxyEnable) ProxyServer=$($ie.ProxyServer) AutoConfigURL=$($ie.AutoConfigURL)"
} catch {}

Section '7. yt-dlp embutido, sozinho (mesmos argumentos do app, teto 150s)'
if (-not $bin) {
    Add 'Sem binarios para testar (app nao encontrado).'
} else {
    $ytdlp = Join-Path $bin 'yt-dlp.exe'
    $qjs = Join-Path $bin 'qjs.exe'
    if (-not (Test-Path $ytdlp)) { Add "FALTA $ytdlp" } else {
        $v = Invoke-Capped -Exe $ytdlp -Arguments @('--version') -TimeoutSeconds 30
        Add "yt-dlp --version -> $($v.Saida.Trim()) (exit $($v.Codigo), $($v.Segundos)s, travou=$($v.Travou))"
        if ($v.Erro) { Add "  stderr: $($v.Erro.Trim())" }

        $args = @('--dump-json', '--no-playlist', '--remote-components', 'ejs:github',
                  '--socket-timeout', '20', '--retries', '2', '--sleep-requests', '1')
        if (Test-Path $qjs) { $args += @('--js-runtimes', "quickjs:$qjs") } else { $args += @('--js-runtimes', 'node') }
        $jar = $null
        $ident = Join-Path $appData 'yt-identity'
        if (Test-Path $ident) {
            $j = Get-ChildItem $ident -Filter 'jar_*.txt' -ErrorAction SilentlyContinue | Select-Object -First 1
            if ($j) { $jar = Join-Path $env:TEMP ('diagjar_' + $j.Name); Copy-Item $j.FullName $jar -Force }
        }
        if ($jar) { $args += @('--cookies', $jar) }
        $args += $URL_VIDEO

        Add ''
        Add ('Comando: yt-dlp ' + ($args -join ' '))
        $r = Invoke-Capped -Exe $ytdlp -Arguments $args -TimeoutSeconds 150
        Add "Resultado: exit=$($r.Codigo)  duracao=$($r.Segundos)s  travou=$($r.Travou)  stdout=$($r.Saida.Length) chars"
        if ($r.Saida) {
            try {
                $j = $r.Saida | ConvertFrom-Json
                Add "Titulo extraido: $($j.title)  |  duracao: $($j.duration)s  |  formatos: $($j.formats.Count)"
            } catch { Add 'Nao veio JSON valido (primeiros 300 chars): ' + $r.Saida.Substring(0, [Math]::Min(300, $r.Saida.Length)) }
        }
        if ($r.Erro) {
            Add ''
            Add '--- ultimas 15 linhas do stderr'
            ($r.Erro -split "`r?`n" | Where-Object { $_ } | Select-Object -Last 15) | ForEach-Object { Add "  $_" }
        }
        if ($jar) { Remove-Item $jar -Force -ErrorAction SilentlyContinue }
    }
}

Section '8. Resultado'
try { $lines | Set-Content -Path $out -Encoding UTF8; Write-Host ''; Write-Host "Relatorio salvo em: $out" -ForegroundColor Green }
catch { Write-Host "Falha ao salvar relatorio: $($_.Exception.Message)" -ForegroundColor Red }
Write-Host ''
Write-Host 'Envie o arquivo .txt gerado. Nada foi alterado nesta maquina.' -ForegroundColor Cyan
