#!/usr/bin/env bash
# Boot the server, exercise the Phase 4 slice, then shut it down.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

DATABASE_URL="${TEST_DATABASE_URL:-postgres://postgres:postgres@127.0.0.1:5432/squid_crm_test}"
PORT="${SMOKE_PORT:-3901}"
BASE="http://127.0.0.1:${PORT}"
LOG="$(mktemp "${TMPDIR:-/tmp}/squid-crm-smoke.XXXXXX")"

cargo build -q -p squid-crm-server

DATABASE_URL="$DATABASE_URL" \
APP_SECRET="smoke-test-secret-at-least-32-characters-long" \
BIND_ADDR="127.0.0.1:${PORT}" \
FRONTEND_URL="http://localhost:3001" \
./target/debug/squid-crm-server >"$LOG" 2>&1 &
SERVER_PID=$!
trap 'kill "$SERVER_PID" 2>/dev/null || true' EXIT

for _ in $(seq 1 40); do
  if curl -fsS "${BASE}/healthz" >/dev/null 2>&1; then break; fi
  sleep 0.25
done

test "$(curl -s "${BASE}/healthz")" = "ok" || { echo "health check failed"; cat "$LOG"; exit 1; }

EMAIL="smoke-$(date +%s)-$$@example.com"
SIGNUP_STATUS=$(curl -s -o /tmp/squid-crm-smoke-signup.json -w '%{http_code}' \
  -X POST "${BASE}/auth/signup" -H 'Content-Type: application/json' \
  -d "{\"email\":\"${EMAIL}\",\"password\":\"super-secret-password\",\"workspaceName\":\"Smoke Co\"}")
test "$SIGNUP_STATUS" = "201" || { echo "signup failed: $SIGNUP_STATUS"; cat /tmp/squid-crm-smoke-signup.json; exit 1; }

ACCESS_TOKEN=$(python3 -c "import json;print(json.load(open('/tmp/squid-crm-smoke-signup.json'))['tokens']['accessOrWorkspaceAgnosticToken']['token'])")

ROLE_ID=$(curl -s -X POST "${BASE}/metadata" -H "Authorization: Bearer ${ACCESS_TOKEN}" -H 'Content-Type: application/json' \
  -d '{"query":"{ getRoles { id label } }"}' \
  | python3 -c "import json,sys;print(next(r['id'] for r in json.load(sys.stdin)['data']['getRoles'] if r['label']=='Member'))")

KEY_STATUS=$(curl -s -o /tmp/squid-crm-smoke-key.json -w '%{http_code}' \
  -X POST "${BASE}/metadata" -H "Authorization: Bearer ${ACCESS_TOKEN}" -H 'Content-Type: application/json' \
  -d "{\"query\":\"mutation(\$input: CreateApiKeyInput!) { createApiKey(input:\$input) { id } }\",\"variables\":{\"input\":{\"name\":\"smoke\",\"expiresAt\":\"2035-01-01T00:00:00.000Z\",\"roleId\":\"${ROLE_ID}\"}}}")
test "$KEY_STATUS" = "200" || { echo "api key creation failed: $KEY_STATUS"; cat /tmp/squid-crm-smoke-key.json; exit 1; }
API_KEY_ID=$(python3 -c "import json;print(json.load(open('/tmp/squid-crm-smoke-key.json'))['data']['createApiKey']['id'])")

KEY_TOKEN_STATUS=$(curl -s -o /tmp/squid-crm-smoke-key-token.json -w '%{http_code}' \
  -X POST "${BASE}/metadata" -H "Authorization: Bearer ${ACCESS_TOKEN}" -H 'Content-Type: application/json' \
  -d "{\"query\":\"mutation(\$id: UUID!, \$expiresAt: String!) { generateApiKeyToken(apiKeyId:\$id, expiresAt:\$expiresAt) { token } }\",\"variables\":{\"id\":\"${API_KEY_ID}\",\"expiresAt\":\"2035-01-01T00:00:00.000Z\"}}")
test "$KEY_TOKEN_STATUS" = "200" || { echo "api key token creation failed: $KEY_TOKEN_STATUS"; cat /tmp/squid-crm-smoke-key-token.json; exit 1; }
TOKEN=$(python3 -c "import json;print(json.load(open('/tmp/squid-crm-smoke-key-token.json'))['data']['generateApiKeyToken']['token'])")

CREATE_STATUS=$(curl -s -o /tmp/squid-crm-smoke-create.json -w '%{http_code}' \
  -X POST "${BASE}/rest/people" -H "Authorization: Bearer ${TOKEN}" -H 'Content-Type: application/json' \
  -d '{"name":{"firstName":"Ada","lastName":"Lovelace"},"emails":{"primaryEmail":"ada@example.com"}}')
test "$CREATE_STATUS" = "201" || { echo "create failed: $CREATE_STATUS"; cat /tmp/squid-crm-smoke-create.json; exit 1; }
python3 - <<'PY'
import json
body = json.load(open('/tmp/squid-crm-smoke-create.json'))
assert body['data']['createPerson']['name']['firstName'] == 'Ada', body
print('create OK: createPerson envelope matches contract')
PY

PERSON_ID=$(python3 -c "import json;print(json.load(open('/tmp/squid-crm-smoke-create.json'))['data']['createPerson']['id'])")
UPDATE_STATUS=$(curl -s -o /tmp/squid-crm-smoke-update.json -w '%{http_code}' \
  -X PATCH "${BASE}/rest/people/${PERSON_ID}" -H "Authorization: Bearer ${TOKEN}" -H 'Content-Type: application/json' \
  -d '{"jobTitle":"Countess"}')
test "$UPDATE_STATUS" = "200" || { echo "update failed: $UPDATE_STATUS"; cat /tmp/squid-crm-smoke-update.json; exit 1; }
python3 -c "import json;b=json.load(open('/tmp/squid-crm-smoke-update.json'));assert b['data']['updatePerson']['jobTitle']=='Countess',b;print('update OK: updatePerson envelope matches contract')"

LIST_STATUS=$(curl -s -o /tmp/squid-crm-smoke-list.json -w '%{http_code}' \
  "${BASE}/rest/people?limit=10" -H "Authorization: Bearer ${TOKEN}")
test "$LIST_STATUS" = "200" || { echo "list failed: $LIST_STATUS"; exit 1; }
python3 - <<'PY'
import json
body = json.load(open('/tmp/squid-crm-smoke-list.json'))
assert body['totalCount'] == 1, body
assert body['data']['people'][0]['name']['firstName'] == 'Ada', body
assert isinstance(body['pageInfo']['startCursor'], str), body
assert isinstance(body['pageInfo']['endCursor'], str), body
assert body['pageInfo']['hasNextPage'] is False, body
print('list OK: totalCount=1, envelope and cursors match contract')
PY

TOKEN="$ACCESS_TOKEN"

METADATA_STATUS=$(curl -s -o /tmp/squid-crm-smoke-metadata.json -w '%{http_code}' \
  -X POST "${BASE}/metadata" -H "Authorization: Bearer ${TOKEN}" -H 'Content-Type: application/json' \
  -d '{"query":"{ objects(paging:{first:100}) { edges { node { nameSingular fieldsList { name type } } } } getViews { id name type viewFields { fieldMetadataId isVisible position } } currentUser { email currentWorkspace { subdomain activationStatus } } }"}')
test "$METADATA_STATUS" = "200" || { echo "metadata failed: $METADATA_STATUS"; cat /tmp/squid-crm-smoke-metadata.json; exit 1; }
python3 - <<'PY'
import json
body = json.load(open('/tmp/squid-crm-smoke-metadata.json'))
assert 'errors' not in body, body
objects = body['data']['objects']['edges']
assert {'person', 'company', 'opportunity', 'task', 'note'} <= {
    edge['node']['nameSingular'] for edge in objects
}, body
node = next(edge['node'] for edge in objects if edge['node']['nameSingular'] == 'person')
fields = {field['name']: field['type'] for field in node['fieldsList']}
assert fields['name'] == 'FULL_NAME', fields
assert fields['emails'] == 'EMAILS', fields
company = next(edge['node'] for edge in objects if edge['node']['nameSingular'] == 'company')
company_fields = {field['name']: field['type'] for field in company['fieldsList']}
assert company_fields['domainName'] == 'LINKS', company_fields
assert company_fields['annualRevenue'] == 'CURRENCY', company_fields
opportunity = next(edge['node'] for edge in objects if edge['node']['nameSingular'] == 'opportunity')
opportunity_fields = {field['name']: field['type'] for field in opportunity['fieldsList']}
assert opportunity_fields['stage'] == 'SELECT', opportunity_fields
assert opportunity_fields['amount'] == 'CURRENCY', opportunity_fields
task = next(edge['node'] for edge in objects if edge['node']['nameSingular'] == 'task')
task_fields = {field['name']: field['type'] for field in task['fieldsList']}
assert task_fields['status'] == 'SELECT', task_fields
assert task_fields['bodyV2'] == 'RICH_TEXT', task_fields
note = next(edge['node'] for edge in objects if edge['node']['nameSingular'] == 'note')
note_fields = {field['name']: field['type'] for field in note['fieldsList']}
assert note_fields['bodyV2'] == 'RICH_TEXT', note_fields
views = body['data']['getViews']
# One per listed object: people, companies, opportunities, tasks, notes, leads.
assert len(views) == 6, body
assert views[0]['name'] == 'All people', body
assert views[0]['type'] == 'TABLE', body
assert len(views[0]['viewFields']) == 5, body
assert body['data']['currentUser']['email'].startswith('smoke-'), body
assert body['data']['currentUser']['currentWorkspace']['activationStatus'] == 'ACTIVE', body
print('metadata OK: objects, fields, default view and boot user match the frontend')
PY

UNAUTH_STATUS=$(curl -s -o /tmp/squid-crm-smoke-unauth.json -w '%{http_code}' "${BASE}/rest/people")
test "$UNAUTH_STATUS" = "403" || { echo "expected 403, got $UNAUTH_STATUS"; exit 1; }
python3 - <<'PY'
import json
body = json.load(open('/tmp/squid-crm-smoke-unauth.json'))
assert body['statusCode'] == 403, body
assert body['error'] == 'FORBIDDEN_EXCEPTION', body
assert body['messages'] == ['Missing authentication token'], body
print('unauth OK: 403 contract matches')
PY

TOKEN="$TOKEN" BASE="$BASE" python3 - <<'PY'
import json, os, urllib.error, urllib.request

base = os.environ["BASE"]
token = os.environ["TOKEN"]

def post(path, payload, bearer):
    req = urllib.request.Request(base + path, data=json.dumps(payload).encode(), method="POST")
    req.add_header("Content-Type", "application/json")
    req.add_header("Authorization", "Bearer " + bearer)
    with urllib.request.urlopen(req, timeout=15) as resp:
        return json.loads(resp.read())

roles = post("/metadata", {"query": "{ getRoles { id label } }"}, token)
role_id = next(r["id"] for r in roles["data"]["getRoles"] if r["label"] == "Member")

key = post("/metadata", {
    "query": "mutation($i: CreateApiKeyInput!) { createApiKey(input: $i) { id } }",
    "variables": {"i": {"name": "smoke", "expiresAt": "2030-01-01T00:00:00Z",
                        "roleId": role_id}},
}, token)
key_id = key["data"]["createApiKey"]["id"]

generated = post("/metadata", {
    "query": "mutation($id: UUID!) { generateApiKeyToken(apiKeyId: $id, expiresAt: \"2030-01-01T00:00:00Z\") { token } }",
    "variables": {"id": key_id},
}, token)
api_token = generated["data"]["generateApiKeyToken"]["token"]

req = urllib.request.Request(base + "/rest/people", headers={"Authorization": "Bearer " + api_token})
with urllib.request.urlopen(req, timeout=15) as resp:
    assert resp.status == 200

post("/metadata", {
    "query": "mutation($i: RevokeApiKeyInput!) { revokeApiKey(input: $i) { id revokedAt } }",
    "variables": {"i": {"id": key_id}},
}, token)

try:
    urllib.request.urlopen(req, timeout=15)
    raise AssertionError("revoked API key was accepted")
except urllib.error.HTTPError as exc:
    assert exc.code == 403, exc.code

print("api key OK: create -> generate -> use -> revoke")
PY

echo "SMOKE PASSED"
