# zecnero.de - Mitminen im Pool zecnero.de (Windows, PowerShell 5.1 oder neuer)
# zecnero.de - mine on the pool zecnero.de (Windows, PowerShell 5.1 or later)
#
# Unabhaengiger Pool, nicht vom Zecnero-Projekt (https://zecnero.org) betrieben.
# Independent pool, not run by the Zecnero project.
#
# Aufruf / usage (PowerShell, ohne Administratorrechte / no admin rights needed):
#   irm https://zecnero.de/start.ps1 | iex
# Mit Optionen / with options:
#   & ([scriptblock]::Create((irm https://zecnero.de/start.ps1))) -Address N1DEINEADRESSE -Threads 4
#
# Optionen: -Address N1...[.worker]  -Threads N  -Worker NAME  -Dir PFAD  -Lang de|en  -NoTls  -DryRun
# Oder als Umgebungsvariablen: ZMR_ADDRESS, ZMR_THREADS, ZMR_WORKER, ZMR_DIR, ZMR_LANG.
# Sprache: Deutsch, wenn Windows auf Deutsch laeuft, sonst Englisch.
#
# Was das Skript tut:
#   1. liest https://zecnero.de/miner.json: die aktuelle offizielle Version von
#      xmrig-zecnero mit SHA256 (vom Server gegen die GPG-Signatur des Zecnero-
#      Release-Keys geprueft),
#   2. gleicht den Hash mit der offiziellen SHA256SUMS auf downloads.zecnero.org ab
#      (und prueft deren Signatur selbst, wenn gpg/Gpg4win installiert ist),
#   3. laedt den Miner von downloads.zecnero.org und prueft den Hash der Datei,
#   4. schreibt %USERPROFILE%\zecnero-miner\config.json und startet den Miner in
#      diesem Fenster (beenden mit Strg+C).
# Es braucht keine Administratorrechte, richtet keinen Autostart ein und aendert
# nichts am System. Entfernen: Ordner %USERPROFILE%\zecnero-miner loeschen.

param(
    [string]$Address = $env:ZMR_ADDRESS,
    [int]$Threads = 0,
    [string]$Worker = $env:ZMR_WORKER,
    [string]$Dir = $env:ZMR_DIR,
    [string]$Lang = $env:ZMR_LANG,
    [switch]$NoTls,
    [switch]$DryRun
)

function Start-ZecneroMiner {
    param([string]$Address, [int]$Threads, [string]$Worker, [string]$Dir, [string]$Lang, [switch]$NoTls, [switch]$DryRun)

    $ErrorActionPreference = 'Stop'
    $ProgressPreference = 'SilentlyContinue'
    [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12

    # Stratum ueber TLS (Port 3334), mit -NoTls ohne (Port 3333).
    if ($NoTls) { $Pool = 'zecnero.de:3333'; $Tls = 'false' } else { $Pool = 'zecnero.de:3334'; $Tls = 'true' }
    $InfoUrl = 'https://zecnero.de/miner.json'
    $Official = 'https://downloads.zecnero.org'
    $KeyUrl = 'https://zecnero.org/zecnero.asc'
    $KeyFpr = 'FFFC8AC02BF7B4B450B43B1F653209A344E75767'
    $Plat = 'windows-x86_64'

    # Sprache: -Lang, sonst die Sprache von Windows.
    if (-not $Lang) { try { $Lang = (Get-Culture).TwoLetterISOLanguageName } catch { $Lang = 'en' } }
    $script:IsDe = ("$Lang".ToLowerInvariant().StartsWith('de'))
    $Site = 'https://zecnero.de/en/'
    if ($script:IsDe) { $Site = 'https://zecnero.de/' }
    # Farben nur im Konsolenfenster und ohne NO_COLOR.
    $Color = (-not $env:NO_COLOR)
    try { if ([Console]::IsOutputRedirected) { $Color = $false } } catch { }

    function T([string]$textDe, [string]$textEn) { if ($script:IsDe) { return $textDe } else { return $textEn } }
    function Say([string]$t) { Write-Host $t }
    function SayC([string]$t, [string]$c) { if ($Color) { Write-Host $t -ForegroundColor $c } else { Write-Host $t } }
    function Row([string]$k, [string]$v, [string]$c) {
        Write-Host ('  ' + $k.PadRight(13)) -NoNewline
        if ($Color -and $c) { Write-Host $v -ForegroundColor $c } else { Write-Host $v }
    }
    function Fail([string]$t) { throw $t }
    function Get-Text([string]$url) {
        $r = Invoke-WebRequest -Uri $url -UseBasicParsing -TimeoutSec 30
        if ($r.Content -is [byte[]]) { return [Text.Encoding]::UTF8.GetString($r.Content) }
        return [string]$r.Content
    }
    function Get-File([string]$url, [string]$dest) {
        Invoke-WebRequest -Uri $url -UseBasicParsing -TimeoutSec 120 -OutFile $dest
    }

    # Vollstaendige Pruefung: Base58Check, 22 Bytes, Praefix N1 (0x0bd3) oder N3 (0x0bd8).
    function Test-Address([string]$a) {
        if ($a -notmatch '^N[13][1-9A-HJ-NP-Za-km-z]{33}$') { return $false }
        $alphabet = '123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz'
        $b = New-Object byte[] 26
        foreach ($ch in $a.ToCharArray()) {
            $carry = $alphabet.IndexOf([string]$ch)
            if ($carry -lt 0) { return $false }
            for ($j = 25; $j -ge 0; $j--) {
                $carry += 58 * $b[$j]
                $b[$j] = [byte]($carry -band 0xff)
                $carry = $carry -shr 8
            }
            if ($carry -ne 0) { return $false }
        }
        $sha = [Security.Cryptography.SHA256]::Create()
        $payload = New-Object byte[] 22
        [Array]::Copy($b, 0, $payload, 0, 22)
        $sum = $sha.ComputeHash($sha.ComputeHash($payload))
        for ($k = 0; $k -lt 4; $k++) { if ($sum[$k] -ne $b[22 + $k]) { return $false } }
        return ($b[0] -eq 0x0b -and ($b[1] -eq 0xd3 -or $b[1] -eq 0xd8))
    }

    function Show-AddressHint([string]$a) {
        if ($a -match '^(nu1|u1)') { Say (T '  Das ist eine abgeschirmte Adresse. Der Pool kann nur an transparente Adressen (N1...) auszahlen.' "  That's a shielded address. The pool can only pay transparent addresses (N1...).") }
        elseif ($a -match '^N[13]') { Say (T '  Tippfehler? Die Pruefsumme der Adresse stimmt nicht.' "  Typo? The address checksum doesn't match.") }
        else { Say (T '  Erwartet: N1... mit 35 Zeichen.' '  Expected: N1... with 35 characters.') }
        Say ((T '  Eine N1-Adresse bekommst du mit zecnero-keygen: ' '  Get an N1 address with zecnero-keygen: ') + $Site + (T '#adresse' '#address'))
    }

    # --- Threads: RandomX braucht 2 MB L3-Cache je Thread ---
    function Get-ThreadPlan {
        $cpus = 0; $l3kb = 0
        try { $procs = @(Get-CimInstance -ClassName Win32_Processor) } catch { $procs = @(Get-WmiObject -Class Win32_Processor) }
        foreach ($p in $procs) {
            $cpus += [int]$p.NumberOfLogicalProcessors
            if ($p.L3CacheSize) { $l3kb += [int]$p.L3CacheSize }
        }
        if ($l3kb -eq 0) {
            try {
                foreach ($c in @(Get-CimInstance -ClassName Win32_CacheMemory | Where-Object { $_.Level -eq 5 })) { $l3kb += [int]$c.InstalledSize }
            } catch { }
        }
        if ($cpus -lt 1) { $cpus = [Environment]::ProcessorCount }
        $byCpu = [Math]::Max(1, $cpus - 1)
        $mb = [Math]::Floor($l3kb / 1024)
        if ($mb -ge 2) {
            $byCache = [Math]::Floor($mb / 2)
            $rec = [Math]::Min($byCpu, $byCache)
            $txt = T "L3 $mb MB -> max. $byCache Threads (2 MB je Thread), $cpus logische Kerne -> max. $byCpu (einer bleibt frei) -> $rec" `
                     "L3 $mb MB -> max. $byCache threads (2 MB each), $cpus logical cores -> max. $byCpu (one stays free) -> $rec"
            $short = (T "L3 $mb MB -> max. $byCache, $cpus Kerne -> max. $byCpu" "L3 $mb MB -> max. $byCache, $cpus cores -> max. $byCpu")
        } else {
            $rec = [Math]::Max(1, [Math]::Floor($cpus / 2))
            $txt = T "Cache-Groesse nicht ermittelbar, $cpus logische Kerne -> die Haelfte: $rec" "Couldn't read the cache size, $cpus logical cores -> half of them: $rec"
            $short = (T "die Haelfte von $cpus Kernen" "half of $cpus cores")
        }
        return @{ Threads = [int]$rec; Text = $txt; Short = $short }
    }

    # Large Pages: Windows gibt sie nur Konten mit dem Recht "Sperren von Seiten im Speicher" (SeLockMemoryPrivilege).
    function Test-LargePages {
        try { return [bool]((whoami /priv | Out-String) -match 'SeLockMemoryPrivilege') } catch { return $false }
    }

    Say (T ('zecnero.de - Mitminen im Pool ' + $Pool + ' (unabhaengiger Pool, PPLNS, 0 % Gebuehr)') ('zecnero.de - mining on the pool ' + $Pool + ' (independent pool, PPLNS, 0 % fee)'))
    Say ''

    if (-not [Environment]::Is64BitOperatingSystem) { Fail (T 'Den offiziellen Miner gibt es nur fuer 64-Bit-Windows.' 'The official miner is only available for 64-bit Windows.') }
    $arch = $env:PROCESSOR_ARCHITEW6432
    if (-not $arch) { $arch = $env:PROCESSOR_ARCHITECTURE }
    if ($arch -ne 'AMD64') { Fail (T "Fuer Windows auf $arch gibt es keinen offiziellen Miner (nur x86-64)." "There's no official miner for Windows on $arch (x86-64 only).") }

    if (-not $Dir) { $Dir = Join-Path $env:USERPROFILE 'zecnero-miner' }
    if ($Threads -le 0 -and $env:ZMR_THREADS) {
        if (-not [int]::TryParse($env:ZMR_THREADS, [ref]$Threads) -or $Threads -lt 1) { Fail (T 'ZMR_THREADS braucht eine ganze Zahl ab 1.' 'ZMR_THREADS needs a whole number from 1.') }
    }

    # Adresse, optional mit .worker
    if (-not $Address) { $Address = '' }
    $Address = $Address.Trim()
    while ($true) {
        if ($Address.Contains('.')) {
            if (-not $Worker) { $Worker = $Address.Substring($Address.IndexOf('.') + 1) }
            $Address = $Address.Substring(0, $Address.IndexOf('.'))
        }
        if (Test-Address $Address) { break }
        if ($Address) { Say ((T 'Ungueltige Adresse: ' 'Invalid address: ') + $Address); Show-AddressHint $Address }
        $Address = (Read-Host (T 'Deine transparente Zecnero-Adresse (N1...)' 'Your transparent Zecnero address (N1...)')).Trim()
        if (-not $Address) { Fail (T 'Abgebrochen.' 'Cancelled.') }
    }

    # Worker-Name: A-Z a-z 0-9 _ -, hoechstens 32 Zeichen
    if (-not $Worker) { $Worker = $env:COMPUTERNAME }
    $Worker = ($Worker -replace '[^A-Za-z0-9_-]', '_')
    if ($Worker.Length -gt 32) { $Worker = $Worker.Substring(0, 32) }
    if (-not $Worker) { $Worker = 'rig' }

    Say ((T 'Adresse:  ' 'Address:  ') + $Address)
    Say "Worker:   $Worker"
    $plan = Get-ThreadPlan
    if ($Threads -gt 0) {
        Say ("Threads:  $Threads (" + (T 'selbst gewaehlt; Empfehlung: ' 'your choice; suggested: ') + $plan.Text + ')')
        $why = (T "selbst gewaehlt, Empfehlung $($plan.Threads)" "your choice, suggested $($plan.Threads)")
    } else {
        $Threads = $plan.Threads; Say "Threads:  $($plan.Text)"; $why = $plan.Short
    }

    $tmp = Join-Path ([IO.Path]::GetTempPath()) ('zecnero-' + [Guid]::NewGuid().ToString('N'))
    New-Item -ItemType Directory -Path $tmp | Out-Null
    try {
        # 1. Version und Hash von zecnero.de
        try { $info = (Get-Text $InfoUrl) | ConvertFrom-Json } catch { Fail ("$InfoUrl " + (T 'nicht erreichbar oder ungueltig. Manueller Weg: ' "can't be reached or is invalid. Manual setup: ") + $Site + '#start') }
        $rel = [string]$info.release
        $entry = $info.files.$Plat
        if ($rel -notmatch '^mainnet-v\d+\.\d+\.\d+$' -or -not $entry) { Fail (T 'miner.json unvollstaendig oder unbekanntes Format.' 'miner.json is incomplete or in an unknown format.') }
        $name = [string]$entry.name
        $hash = ([string]$entry.sha256).ToLowerInvariant()
        if ($name -notmatch '^xmrig-zecnero-[A-Za-z0-9._-]+$' -or $hash -notmatch '^[0-9a-f]{64}$') { Fail (T 'miner.json enthaelt einen ungueltigen Eintrag.' 'miner.json has an invalid entry.') }
        $base = "$Official/$rel"
        Say ("Miner:    xmrig-zecnero " + (T 'aus ' 'from ') + "$rel ($name)")

        try {
            $latest = (Get-Text "$Official/mainnet/LATEST").Trim()
            if ($latest -and $latest -ne $rel) {
                Say (T "Hinweis: Offiziell gibt es schon $latest. zecnero.de hat bisher $rel geprueft," "Note: $latest is already out. zecnero.de has checked $rel so far,")
                Say (T "         das Skript nimmt $rel. Spaetestens in einer Stunde ist die neue Version dran." "      so this run uses $rel. The new version follows within an hour.")
            }
        } catch { }

        # 2. Zweite Quelle: offizielle SHA256SUMS
        $sumsFile = Join-Path $tmp 'SHA256SUMS'
        try { Get-File "$base/SHA256SUMS" $sumsFile } catch { Fail ("$base/SHA256SUMS " + (T 'nicht erreichbar.' "can't be reached.")) }
        $sums = [IO.File]::ReadAllText($sumsFile)
        $offHash = $null
        foreach ($line in ($sums -split "`n")) {
            $f = $line.Trim() -split '\s+'
            if ($f.Count -eq 2 -and ($f[1] -eq $name -or $f[1] -eq "*$name")) { $offHash = $f[0].ToLowerInvariant(); break }
        }
        if ($offHash -ne $hash) { Fail (T 'Hash aus zecnero.de/miner.json und offizieller SHA256SUMS stimmen nicht ueberein. Abbruch.' "The hash in zecnero.de/miner.json doesn't match the official SHA256SUMS. Stopping.") }

        $gpg = Get-Command gpg -ErrorAction SilentlyContinue
        if ($gpg) {
            $sigFile = Join-Path $tmp 'SHA256SUMS.asc'; $keyFile = Join-Path $tmp 'key.asc'
            try { Get-File "$base/SHA256SUMS.asc" $sigFile; Get-File $KeyUrl $keyFile } catch { Fail (T 'Signatur oder Schluessel nicht abrufbar.' "Couldn't download the signature or the key.") }
            $home2 = Join-Path $tmp 'gnupg'; New-Item -ItemType Directory -Path $home2 | Out-Null
            $ErrorActionPreference = 'Continue'
            & $gpg.Source --homedir $home2 --batch --quiet --import $keyFile 2>$null | Out-Null
            $st = & $gpg.Source --homedir $home2 --batch --status-fd 1 --verify $sigFile $sumsFile 2>$null
            $ErrorActionPreference = 'Stop'
            $ok = @($st | Where-Object { $_ -match "^\[GNUPG:\] VALIDSIG .* $KeyFpr$" }).Count -gt 0
            if (-not $ok) { Fail (T 'GPG: SHA256SUMS ist nicht vom Zecnero-Release-Key signiert. Abbruch.' "GPG: SHA256SUMS isn't signed by the Zecnero release key. Stopping.") }
            Say ((T 'Pruefung: Hash in zecnero.de/miner.json = offizielle SHA256SUMS, Signatur gut' 'Check:    hash in zecnero.de/miner.json = official SHA256SUMS, good signature') + " ($KeyFpr)")
        } else {
            Say (T 'Pruefung: Hash in zecnero.de/miner.json = offizielle SHA256SUMS (ohne gpg keine eigene Signaturpruefung)' 'Check:    hash in zecnero.de/miner.json = official SHA256SUMS (no gpg, so no signature check here)')
        }

        # 3. Herunterladen und pruefen
        $zip = Join-Path $tmp $name
        Say ((T 'Lade     ' 'Download ') + "$base/$name ...")
        try { Get-File "$base/$name" $zip } catch { Fail ((T 'Download fehlgeschlagen: ' 'Download failed: ') + $_.Exception.Message) }
        $got = (Get-FileHash -Algorithm SHA256 -Path $zip).Hash.ToLowerInvariant()
        if ($got -ne $hash) { Fail (T "SHA256 der Datei stimmt nicht (erwartet $hash, bekommen $got). Abbruch." "The file's SHA256 is wrong (expected $hash, got $got). Stopping.") }
        Say "SHA256:   $got  ok"

        $x = Join-Path $tmp 'x'
        try { Expand-Archive -Path $zip -DestinationPath $x -Force } catch { Fail ((T 'Entpacken fehlgeschlagen. Vielleicht blockiert der Virenscanner den Miner. ' "Couldn't unpack. Maybe your antivirus is blocking the miner. ") + "($($_.Exception.Message))") }
        $newExe = Join-Path $x 'xmrig-zecnero.exe'
        if (-not (Test-Path $newExe)) {
            Fail (T ("xmrig-zecnero.exe fehlt nach dem Entpacken. Vermutlich hat der Virenscanner die Datei entfernt. Miner werden oft gemeldet. " +
                     "Wenn du dem Hash vertraust, nimm nur den Ordner $Dir von der Pruefung aus, schalte den Scanner nicht ab.") `
                    ("xmrig-zecnero.exe is missing after unpacking. Your antivirus probably removed it; miners are often flagged. " +
                     "If you trust the checksum, exclude only the folder $Dir. Don't turn the scanner off."))
        }
        New-Item -ItemType Directory -Force -Path $Dir | Out-Null
        $exe = Join-Path $Dir 'xmrig-zecnero.exe'
        try { Copy-Item -Path $newExe -Destination $exe -Force } catch { Fail ((T "Kann $exe nicht ersetzen. Laeuft der Miner noch? " "Can't replace $exe. Is the miner still running? ") + "($($_.Exception.Message))") }
        $utf8 = New-Object Text.UTF8Encoding $false
        [IO.File]::WriteAllText((Join-Path $Dir 'VERSION'), "$rel`n", $utf8)

        # 4. Konfiguration
        $rx = (@(1..$Threads | ForEach-Object { '-1' }) -join ', ')
        $conf = Join-Path $Dir 'config.json'
        if (Test-Path $conf) { Copy-Item -Path $conf -Destination "$conf.alt" -Force }
        $json = @"
{
    "autosave": false,
    "background": false,
    "colors": true,
    "donate-level": 0,
    "donate-over-proxy": 0,
    "print-time": 60,
    "health-print-time": 0,
    "retries": 5,
    "retry-pause": 5,
    "http": { "enabled": false },
    "randomx": { "init": -1, "mode": "auto", "1gb-pages": false, "rdmsr": false, "wrmsr": false, "cache_qos": false, "numa": true },
    "cpu": {
        "enabled": true,
        "huge-pages": true,
        "huge-pages-jit": false,
        "hw-aes": null,
        "priority": null,
        "max-threads-hint": 100,
        "yield": true,
        "rx": [$rx]
    },
    "opencl": false,
    "cuda": false,
    "pools": [
        { "url": "$Pool", "algo": "rx/zecnero2", "user": "$Address.$Worker", "pass": "x", "keepalive": true, "tls": $Tls }
    ]
}
"@
        [IO.File]::WriteAllText($conf, $json, $utf8)
    } finally {
        Remove-Item -Recurse -Force -Path $tmp -ErrorAction SilentlyContinue
    }

    # Large Pages: nur pruefen und erklaeren. Einschalten braucht einmal Administratorrechte.
    $lp = Test-LargePages
    if (-not $lp) {
        Say ''
        SayC (T 'Large Pages ("Sperren von Seiten im Speicher") sind fuer dein Konto nicht freigegeben. Ohne sie ist der Miner etwa 20 % langsamer.' `
                "Large pages (""Lock pages in memory"") aren't enabled for your account. Without them the miner is about 20 % slower.") 'Yellow'
        Say (T '  Einmalig einschalten (braucht Administratorrechte, danach ab- und wieder anmelden):' '  To turn them on once (needs admin rights, then sign out and back in):')
        Say (T '  - Windows Pro/Enterprise/Education: Win+R, secpol.msc, Lokale Richtlinien > Zuweisen von Benutzerrechten >' '  - Windows Pro/Enterprise/Education: Win+R, secpol.msc, Local Policies > User Rights Assignment >')
        Say (T '    "Sperren von Seiten im Speicher", dein Konto hinzufuegen.' '    "Lock pages in memory", add your account.')
        Say (T '  - Windows Home: PowerShell als Administrator (mit deinem eigenen Konto) im Ordner des Miners:' '  - Windows Home: PowerShell as administrator (with your own account) in the miner folder:')
        Say "      cd `"$Dir`"; .\xmrig-zecnero.exe --bench=1M -a rx/zecnero2 --no-color"
        Say (T '    Wenn er "Huge pages support was successfully enabled" meldet: Strg+C, abmelden, anmelden.' '    When it says "Huge pages support was successfully enabled": Ctrl+C, sign out, sign back in.')
        Say (T '  Details: https://zecnero.org/mine (Huge pages on Windows). Das Skript aendert daran nichts.' "  Details: https://zecnero.org/mine (Huge pages on Windows). This script doesn't change it.")
    }

    $stat = $Site + "pool/?addr=$Address"
    Say ''
    SayC ('  ' + (T 'zecnero.de Pool - alles bereit' 'zecnero.de pool - ready to go')) 'Yellow'
    Say '  ----------------------------------------------------------------'
    Row (T 'Adresse' 'Address') $Address 'White'
    Row 'Worker' $Worker ''
    Row 'Pool' ("$Pool  (" + $(if ($NoTls) { T 'ohne TLS' 'no TLS' } else { 'TLS' }) + ', ' + (T 'PPLNS, 0 % Gebuehr (Aktion)' 'PPLNS, 0 % fee (promotion)') + ')') ''
    Row 'Threads' "$Threads  ($why)" ''
    if ($lp) { Row 'Large Pages' (T 'Recht vorhanden' 'allowed') 'Green' } else { Row 'Large Pages' (T 'aus - kostet etwa 20 % Leistung' 'off - costs about 20 % speed') 'Yellow' }
    Row 'Miner' ("xmrig-zecnero $rel, SHA256 " + (T 'geprueft' 'checked') + ' OK') 'Green'
    Row (T 'Konfig' 'Config') $conf ''
    Say '  ----------------------------------------------------------------'
    SayC ('  > ' + (T 'Deine Statistik: ' 'Your stats: ') + $stat) 'Cyan'
    Say '  ----------------------------------------------------------------'
    Say ('  ' + (T 'Beenden mit Strg+C. Spaeter wieder starten: ' 'Stop with Ctrl+C. Start again later: ') + "cd `"$Dir`"; .\xmrig-zecnero.exe -c config.json")
    Say ''

    Push-Location $Dir
    try {
        if ($DryRun) {
            Say (T '-DryRun: Konfig wird nur geprueft, es wird nicht gemint.' '-DryRun: only checking the config, not mining.')
            & $exe -c config.json --dry-run
        } else {
            & $exe -c config.json
        }
    } finally {
        Pop-Location
        Say ''
        SayC ((T 'Miner beendet. Deine Statistik: ' 'Miner stopped. Your stats: ') + $stat) 'Cyan'
    }
}

# Kein "exit": bei "irm | iex" wuerde das das PowerShell-Fenster schliessen.
try {
    Start-ZecneroMiner -Address $Address -Threads $Threads -Worker $Worker -Dir $Dir -Lang $Lang -NoTls:$NoTls -DryRun:$DryRun
} catch {
    Write-Host ''
    $label = 'ERROR: '
    try { if (("$Lang" -eq '' -and (Get-Culture).TwoLetterISOLanguageName -eq 'de') -or "$Lang".ToLowerInvariant().StartsWith('de')) { $label = 'FEHLER: ' } } catch { }
    Write-Host ($label + $_.Exception.Message) -ForegroundColor Red
}
