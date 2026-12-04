#!/usr/bin/env bash
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
script="$here/../introspect.sql"
sqlws_bin="${SQLWS:-sqlws}"
temporal="${SQLWS_TEMPORAL:-1}"
images=("$@")
if [[ ${#images[@]} -eq 0 ]]; then
  images=(postgres:14-alpine postgres:16 postgres:18)
fi

failures=0
fail() { echo "  FAIL $1"; failures=$((failures + 1)); }
pass() { echo "  ok   $1"; }

without_temporal() {
  local out="${1%.toml}.pre-temporal.toml"
  sed -E -e 's/type = "(date|timestamp|timestamptz)"/type = "text"/' "$1" >"$out"
  echo "$out"
}

expect_exit() {
  local label="$1" expected="$2" schema="$3" query="$4" actual=0
  if [[ $temporal == 0 ]]; then schema="$(without_temporal "$schema")"; fi
  "$sqlws_bin" check --schema "$schema" "$query" >/dev/null 2>&1 || actual=$?
  if [[ $actual -eq $expected ]]; then pass "$label"; else fail "$label: sqlws exit $actual, expected $expected"; fi
}

law_breaks_in_database() {
  local query="$1" law body
  law="$(sed -n 's/^-- @law //p' "$query")"
  body="$(grep -v '^--' "$query" | tr '\n' ' ' | sed 's/; *$//')"
  case "$law" in
    unique\(*)
      law="${law#unique(}"
      psql "$url" -X -A -t -c "SELECT EXISTS (SELECT 1 FROM ($body) q GROUP BY ${law%)} HAVING count(*) > 1)"
      ;;
    not_null\(*)
      law="${law#not_null(}"
      psql "$url" -X -A -t -c "SELECT EXISTS (SELECT 1 FROM ($body) q WHERE ${law%)} IS NULL)"
      ;;
    *) echo "unsupported law in $query" >&2; return 1 ;;
  esac
}

expect_database() {
  local label="$1" expected="$2" query="$3" actual
  actual="$(law_breaks_in_database "$query")"
  if [[ $actual == "$expected" ]]; then pass "$label"; else fail "$label: database says $actual, expected $expected"; fi
}

expect_note() {
  local label="$1" pattern="$2" file="$3"
  if grep -qE "$pattern" "$file"; then pass "$label"; else fail "$label: no line matches /$pattern/"; fi
}

expect_absent() {
  local label="$1" pattern="$2" file="$3"
  if grep -qE "$pattern" "$file"; then fail "$label: a line matches /$pattern/"; else pass "$label"; fi
}

expect_refusal() {
  local label="$1" pattern="$2"
  shift 2
  local out status=0
  out="$(psql "$url" -X -f "$script" "$@" 2>&1)" || status=$?
  if [[ $status -ne 0 ]] && grep -qE "$pattern" <<<"$out"; then pass "$label"; else fail "$label: exit $status, output: ${out:0:200}"; fi
}

for image in "${images[@]}"; do
  name="sqlws-schema-test-$$"
  work="$(mktemp -d)"
  trap 'docker rm -f "$name" >/dev/null 2>&1 || true; rm -rf "$work"' EXIT
  echo "== $image"
  docker run -d --name "$name" -e POSTGRES_PASSWORD=test -p 127.0.0.1::5432 "$image" >/dev/null
  port="$(docker port "$name" 5432/tcp | head -1 | sed 's/.*://')"
  url="postgresql://postgres:test@127.0.0.1:$port/postgres"
  for _ in $(seq 1 60); do
    if psql "$url" -X -q -c 'select 1' >/dev/null 2>&1; then break; fi
    sleep 1
  done
  major="$(psql "$url" -X -A -t -c "select current_setting('server_version_num')::int / 10000")"

  psql "$url" -X -q -v ON_ERROR_STOP=1 -f "$here/traps.sql" >/dev/null
  if [[ $major -ge 15 ]]; then psql "$url" -X -q -v ON_ERROR_STOP=1 -f "$here/traps-pg15.sql" >/dev/null; fi
  if [[ $major -ge 18 ]]; then psql "$url" -X -q -v ON_ERROR_STOP=1 -f "$here/traps-pg18.sql" >/dev/null; fi

  schema="$work/schema.toml"
  psql "$url" -X -f "$script" -o "$schema"

  sound=("$here"/cases/sound-*.sql)
  precise=("$here"/cases/precise-*.sql)
  if [[ $major -ge 18 ]]; then sound+=("$here"/cases/pg18-sound-*.sql); fi
  if [[ $temporal != 0 ]]; then
    sound+=("$here"/cases/temporal-sound-*.sql)
    precise+=("$here"/cases/temporal-precise-*.sql)
  fi
  for query in "${sound[@]}"; do
    expect_database "$(basename "$query") breaks on real rows" t "$query"
    expect_exit "$(basename "$query") reports a counterexample" 1 "$schema" "$query"
  done
  for query in "${precise[@]}"; do
    if [[ $(basename "$query") == precise-nulls-not-distinct.sql && $major -lt 15 ]]; then continue; fi
    expect_database "$(basename "$query") holds on real rows" f "$query"
    expect_exit "$(basename "$query") is proven" 0 "$schema" "$query"
  done

  expect_note "partial unique index is reported" 'orders: unique index "orders_open_per_customer" covers only' "$schema"
  expect_note "expression unique index is reported" 'customers: unique index "customers_email_lower_key" is on an expression' "$schema"
  expect_note "composite foreign key is reported" 'shipments: foreign key .* spans several columns' "$schema"
  expect_note "NOT VALID foreign key is reported" 'shipments: foreign key "shipments_warehouse_fk" is NOT VALID' "$schema"
  expect_note "inheritance parent is reported" 'vehicles: has child tables' "$schema"
  expect_note "opaque column carries its real type" 'name = "id", type = "text", nullable = false }, # uuid$' "$schema"
  for column in created_at:timestamptz happened_on:date open_time:timestamptz close_time:timestamptz \
    local_open:timestamp local_close:timestamp listed_on:date settles_on:date last_tick:timestamptz; do
    expect_note "${column%%:*} is written as ${column#*:}" "name = \"${column%%:*}\", type = \"${column#*:}\", nullable = (true|false) },\$" "$schema"
  done
  expect_note "timestamptz array stays opaque" 'name = "ticks", type = "text", nullable = true }, # timestamp with time zone\[\]$' "$schema"
  expect_note "domain over a timestamptz array stays opaque" 'name = "tick_batch", type = "text", nullable = true }, # tick_list$' "$schema"
  expect_note "time stays opaque" 'name = "open_clock", type = "text", nullable = true }, # time without time zone$' "$schema"
  expect_note "interval stays opaque" 'name = "bar_length", type = "text", nullable = true }, # interval$' "$schema"
  expect_note "foreign key from date to timestamp is reported" 'candles: foreign key "candles_trade_day_fkey" joins columns that map to different sqlws types' "$schema"
  expect_note "foreign key through a date domain is written" '^child_column = "listed_on"$' "$schema"
  if [[ $major -ge 18 ]]; then
    expect_note "NOT ENFORCED foreign key is reported" 'refunds: foreign key "refunds_order_fk" is NOT ENFORCED' "$schema"
    expect_note "NOT VALID not-null is reported" 'refunds: NOT NULL on "reason" is NOT VALID' "$schema"
  fi
  expect_absent "connection details stay out of the file" '127\.0\.0\.1|postgresql://|POSTGRES_PASSWORD' "$schema"
  expect_note "skipped view is named" 'Not listed \(view\): paid_orders' "$schema"
  expect_note "skipped partition is counted" '1 partition is not listed' "$schema"
  expect_absent "dropped column is left out" 'legacy_code' "$schema"
  expect_absent "partition is not listed by default" 'name = "events_2026"' "$schema"
  expect_absent "view is not listed by default" 'name = "paid_orders"' "$schema"
  expect_absent "schema off the search path is not listed" 'name = "invoices"' "$schema"

  subset="$work/subset.toml"
  psql "$url" -X -v tables='orders,paid_orders' -f "$script" -o "$subset"
  expect_note "table filter keeps the named table" 'name = "orders"' "$subset"
  expect_note "table filter admits a view by name" 'paid_orders: is a view' "$subset"
  expect_note "foreign key to an absent parent is reported" 'orders: foreign key .* points at public.customers, which is not in this file' "$subset"
  expect_absent "table filter drops the other tables" 'name = "customers"' "$subset"
  expect_exit "filtered schema loads in sqlws" 0 "$subset" "$here/cases/precise-primary-key.sql"

  added="$work/added.toml"
  psql "$url" -X -v include='paid_orders' -f "$script" -o "$added"
  expect_note "include adds a view" 'paid_orders: is a view' "$added"
  expect_note "include keeps the default tables" 'name = "customers"' "$added"
  expect_absent "an included view is no longer reported as skipped" 'Not listed \(view\): paid_orders' "$added"

  both="$work/both.toml"
  psql "$url" -X -v schemas='billing,public' -f "$script" -o "$both"
  expect_note "schema list order decides a name clash" 'public.orders: left out, "billing.orders" comes first' "$both"
  expect_note "second schema is included" 'name = "invoices"' "$both"

  expect_refusal "unknown table is refused" 'sqlws-schema: not found: nope' -v tables='orders,nope'
  expect_refusal "unknown include is refused" 'sqlws-schema: not found: nope' -v include='nope'
  expect_refusal "same name from two schemas is refused" 'more than one schema: orders' -v tables='public.orders,billing.orders'
  expect_refusal "empty schema list is refused" 'no tables found in schemas: nowhere' -v schemas='nowhere'

  docker rm -f "$name" >/dev/null
  rm -rf "$work"
  trap - EXIT
done

echo "failures: $failures"
exit "$((failures > 0))"
