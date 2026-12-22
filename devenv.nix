{
  config,
  lib,
  pkgs,
  ...
}:
let
  database = "runway";
  apiPort = config.processes.api.ports.api.value;
  adminPort = config.processes.api.ports.admin.value;

  # The services export how to reach them: Postgres as a Unix socket and
  # RustFS as an address. Nothing below repeats a port or a socket path.
  databaseUrl = "postgres:///${database}?host=${config.env.PGHOST}&port=${toString config.env.PGPORT}&user=${database}";

  # The dev Admin and Client, so `devenv up` can sign in and call `/v1` at once.
  # Fixed, documented values, not secrets (ADR 0013), so the store may hold them.
  # The declaration has the format the NixOS module writes, and the credentials
  # are the files `runway-api` reads from `$CREDENTIALS_DIRECTORY`.
  devAdminPassword = "runway-dev-password";
  devClientKey = "MDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3ODlhYmNkZWY";
  devDeclared = (pkgs.formats.json { }).generate "runway-declared-dev.json" {
    admins.dev.passwordCredential = "admin-password.dev";
    clients.dev.keyCredentials = [ "client-key.dev.0" ];
  };
  devCredentials = pkgs.runCommand "runway-dev-credentials" { } ''
    mkdir -p $out
    printf '%s' ${lib.escapeShellArg devAdminPassword} > $out/admin-password.dev
    printf '%s' ${lib.escapeShellArg devClientKey} > $out/client-key.dev.0
  '';

  inherit (pkgs)
    deadnix
    nixfmt
    sqlx-cli
    statix
    ;
in
{
  languages.rust.enable = true;

  packages = [
    deadnix
    nixfmt
    sqlx-cli
    statix
  ];

  scripts.bench = {
    description = "Seed a synthetic catalogue, measure the Catalogue API and write a report";
    exec = "cargo run -p runway-bench --bin bench -- \"$@\"";
  };

  services.postgres = {
    enable = true;
    package = pkgs.postgresql_18;
    settings.shared_preload_libraries = "pg_stat_statements";
    # A plain `runway` role owns the database, so the URL names it instead of
    # whatever user the shell runs as; it creates each test's own database.
    initialDatabases = [
      {
        name = database;
        user = database;
      }
    ];
    initialScript = "ALTER ROLE ${database} CREATEDB;";
  };

  services.rustfs = {
    enable = true;
    accessKey = "runway";
    secretKey = "runway-secret";
  };

  env = {
    DATABASE_URL = databaseUrl;
    RUNWAY_S3_ENDPOINT = "http://${config.env.RUSTFS_ADDRESS}";
    RUNWAY_S3_ACCESS_KEY_ID = config.env.RUSTFS_ACCESS_KEY;
    RUNWAY_S3_SECRET_ACCESS_KEY = config.env.RUSTFS_SECRET_KEY;
    # Test defaults: a 10 GB budget, and a random Crawl Order from a fixed
    # seed. Production leaves the budget unset and the order `oldest`.
    RUNWAY_STORAGE_BUDGET = "10GB";
    RUNWAY_CRAWL_ORDER = "random";
    RUNWAY_CRAWL_SEED = "2026";
  };

  # The `sqlx::query!` macros need the schema when they compile, so the
  # migrations run before either binary is built. `enterTest` migrates for the
  # same reason: clippy and the tests expand the same macros.
  tasks."runway:migrate" = {
    exec = "sqlx migrate run";
    after = [ "devenv:processes:postgres" ];
    wantedBy = [ "devenv:processes:postgres" ];
  };

  # Neither binary runs under `devenv test`: the tests start their own, and a
  # test run must never crawl the real firstVIEW.
  processes = lib.optionalAttrs (!config.devenv.isTesting) {
    worker = {
      exec = "exec cargo run --bin runway-worker";
      after = [
        "devenv:processes:postgres"
        "devenv:processes:rustfs"
        "runway:migrate"
      ];
    };

    api = {
      exec = "exec cargo run --bin runway-api";
      ports.api.allocate = 8080;
      ports.admin.allocate = 8081;
      env = {
        RUNWAY_API_LISTEN = "127.0.0.1:${toString apiPort}";
        RUNWAY_ADMIN_LISTEN = "127.0.0.1:${toString adminPort}";
        RUNWAY_API_PUBLIC_URL = "http://127.0.0.1:${toString apiPort}";
        # Only the `api` process reconciles: the Worker, the shell and
        # `devenv test` keep their own settings.
        RUNWAY_API_DECLARED_FILE = "${devDeclared}";
        CREDENTIALS_DIRECTORY = "${devCredentials}";
      };
      after = [
        "devenv:processes:postgres"
        "devenv:processes:rustfs"
        "runway:migrate"
      ];
      ready.http.get = {
        host = "127.0.0.1";
        port = apiPort;
        path = "/v1/openapi.json";
      };
    };
  };

  # The checks to run while working on a change, in seconds for one test file
  # instead of the 12 to 17 minutes of `devenv test`: on the Postgres
  # `devenv up` runs, which they leave running. Arguments go to `cargo test`, so
  # `check -p runway-api --test feed` runs one test file; with none, every test.
  scripts.check = {
    description = "Run fmt, clippy, cargo test (given arguments, or the workspace) and the schema tests on the running stack";
    exec = ''
      set -euo pipefail
      [ "$#" -gt 0 ] || set -- --workspace
      sqlx migrate run
      export CARGO_BUILD_WARNINGS=deny
      cargo fmt --check
      cargo clippy --workspace --all-targets
      cargo test "$@"
      nix run .#schema-test
    '';
  };

  # `check`, then the slow checks: the docs, the Benchmark smoke run, the Nix
  # checks and the package build with its NixOS VM tests.
  enterTest = ''
    check
    export CARGO_BUILD_WARNINGS=deny
    RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --workspace
    bench --scale 0.001 --smoke
    nix fmt -- --ci
    statix check .
    deadnix --fail .
    nix flake check
  '';
}
