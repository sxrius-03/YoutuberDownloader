# Piso frio da análise via binário bundlado. Uso: .\scripts\measure-analyze.ps1
$bin = (Resolve-Path .\bin\yt-dlp.exe).Path
$out = Join-Path $env:TEMP 'yd-probe2'
New-Item -ItemType Directory -Force -Path $out | Out-Null
function T ($label, $file, $argList, $capMs) {
    $sw = [Diagnostics.Stopwatch]::StartNew()
    $p = Start-Process -FilePath $bin -ArgumentList $argList -RedirectStandardOutput (Join-Path $out $file) -RedirectStandardError (Join-Path $out ($file + '.err')) -NoNewWindow -PassThru
    $done = $p.WaitForExit($capMs); $sw.Stop()
    if (-not $done) { $p.Kill(); '{0,-30} TIMEOUT>{1}s' -f $label, ($capMs / 1000) }
    else { '{0,-30} {1,7:N2}s  exit={2}' -f $label, $sw.Elapsed.TotalSeconds, $p.ExitCode }
}
$lean = @('--dump-json','--no-playlist','--no-warnings','--socket-timeout','10','--retries','2')
T 'startup --version' 'ver.txt' @('--version') 30000
T 'VIDEO lean watch' 'v-watch.json' ($lean + @('https://www.youtube.com/watch?v=dQw4w9WgXcQ')) 120000
T 'VIDEO lean music' 'v-music.json' ($lean + @('https://music.youtube.com/watch?v=dQw4w9WgXcQ')) 120000
T 'VIDEO lean shorts' 'v-shorts.json' ($lean + @('https://www.youtube.com/shorts/dQw4w9WgXcQ')) 120000
T 'VIDEO lean youtu.be' 'v-short.json' ($lean + @('https://youtu.be/dQw4w9WgXcQ')) 120000
T 'PLAYLIST lean flat' 'p-lean.txt' @('--flat-playlist','--dump-json','--no-warnings','--socket-timeout','10','--retries','2','https://www.youtube.com/playlist?list=PLrAXtmErZgOeiKm4sgNOknGvNjby9efdf') 120000
