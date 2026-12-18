#!/bin/sh
# Kopiert das Let's-Encrypt-Zertifikat für die Pool-Bridge (Stratum über TLS, Port 3334).
# Erst den Schlüssel, dann das Zertifikat: Die Bridge lädt neu, sobald sich das Zertifikat ändert.
set -eu
L=/etc/letsencrypt/live/zecnero.de; D=/etc/zecnero/tls
install -o root -g zecnero -m 0640 "$L/privkey.pem" "$D/privkey.pem.new" && mv -f "$D/privkey.pem.new" "$D/privkey.pem"
install -o root -g zecnero -m 0640 "$L/fullchain.pem" "$D/fullchain.pem.new" && mv -f "$D/fullchain.pem.new" "$D/fullchain.pem"
