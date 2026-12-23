#!/bin/sh
# Runs a throwaway Matrix server (Synapse) on http://localhost:8008, for testing.
#
#   e2e/server.sh [folder]
#
# Everything it keeps is in that folder, which is `target/matrix-server` by default. Delete the
# folder to start over. Needs Python 3.10 or newer.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
folder=${1:-$here/../target/matrix-server}
mkdir -p "$folder"
cd "$folder"

if [ ! -x venv/bin/python ]; then
    python3 -m venv venv
    venv/bin/pip install --quiet matrix-synapse
fi
if [ ! -f homeserver.yaml ]; then
    venv/bin/python -m synapse.app.homeserver --server-name localhost \
        --config-path homeserver.yaml --generate-config --report-stats=no
    # Not every machine has IPv6.
    sed -i.bak "s/'::1', *//; /- ::1$/d" homeserver.yaml
    cat >> homeserver.yaml <<'YAML'

# Only for tests: anyone may make an account, and as fast as they like.
enable_registration: true
enable_registration_without_verification: true
suppress_key_server_warning: true
user_directory: { enabled: true, search_all_users: true }
allow_public_rooms_without_auth: true
room_list_publication_rules: [{ action: allow }]
rc_message: &fast { per_second: 1000, burst_count: 1000 }
rc_registration: *fast
rc_login: { address: *fast, account: *fast, failed_attempts: *fast }
rc_joins: { local: *fast, remote: *fast }
rc_invites: { per_room: *fast, per_user: *fast, per_issuer: *fast }
rc_room_creation: *fast
YAML
fi
exec venv/bin/python -m synapse.app.homeserver --config-path homeserver.yaml
