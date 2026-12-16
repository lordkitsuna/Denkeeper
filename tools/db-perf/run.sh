#!/bin/sh
# Builds the synthetic library in a fresh database and runs the query
# budgets against it (PLAN.md step 10, D34). Needs psql and sqlx-cli.
#
#   PERF_DATABASE_URL=postgres://user@host:port/sonarr_perf tools/db-perf/run.sh [seed|bench|all]
#
# `seed` drops and creates the database named in PERF_DATABASE_URL: never
# point it at a real one. With PERF_EXPLAIN=1 it also turns on auto_explain
# for that database, so the server log holds the plan of every statement
# over 15 ms while the bench runs.
set -eu

here=$(dirname "$0")
root=$here/../..
: "${PERF_DATABASE_URL:?set PERF_DATABASE_URL to a throwaway database}"
step=${1:-all}

if [ "$step" = seed ] || [ "$step" = all ]; then
    DATABASE_URL=$PERF_DATABASE_URL sqlx database drop -y
    DATABASE_URL=$PERF_DATABASE_URL sqlx database create
    DATABASE_URL=$PERF_DATABASE_URL sqlx migrate run --source "$root/crates/denkeeper-db/migrations"
    psql -X -q "$PERF_DATABASE_URL" -f "$here/seed.sql"
    if [ "${PERF_EXPLAIN:-0}" = 1 ]; then
        psql -X -q "$PERF_DATABASE_URL" <<'SQL'
DO $$ BEGIN
    EXECUTE format('ALTER DATABASE %I SET session_preload_libraries = %L', current_database(), 'auto_explain');
    EXECUTE format('ALTER DATABASE %I SET auto_explain.log_min_duration = %L', current_database(), '15ms');
    EXECUTE format('ALTER DATABASE %I SET auto_explain.log_analyze = on', current_database());
    EXECUTE format('ALTER DATABASE %I SET auto_explain.log_buffers = on', current_database());
END $$;
SQL
    fi
fi

if [ "$step" = bench ] || [ "$step" = all ]; then
    cd "$root"
    cargo test --release -p denkeeper-server --features db-bench --test db_bench -- --nocapture
fi
