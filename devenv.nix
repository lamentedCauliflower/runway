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
  databaseUrl = "postgres:///${database}?host=${config.env.PGHOST}&port=${toString config.env.PGPORT}";
in
{
  languages.rust.enable = true;

  packages = with pkgs; [
    deadnix
    nixfmt
    sqlx-cli
    statix
  ];

  services.postgres = {
    enable = true;
    package = pkgs.postgresql_18;
    initialDatabases = [ { name = database; } ];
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

  # Neither binary runs under `devenv test`: the tests start their own, and a
  # test run must never crawl the real firstVIEW.
  processes = lib.optionalAttrs (!config.devenv.isTesting) {
    worker = {
      exec = "exec cargo run --bin runway-worker";
      after = [
        "devenv:processes:postgres"
        "devenv:processes:rustfs"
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
      };
      after = [
        "devenv:processes:postgres"
        "devenv:processes:rustfs"
      ];
      ready.http.get = {
        host = "127.0.0.1";
        port = apiPort;
        path = "/v1/openapi.json";
      };
    };
  };

  # The migrations are what `query!` reads: `cargo build`, `cargo clippy` and
  # `cargo sqlx prepare` compile against the database, so it holds the schema
  # whenever Postgres is up, not only after the Worker has started.
  tasks."runway:migrate" = {
    exec = "sqlx migrate run";
    after = [ "devenv:processes:postgres" ];
    wantedBy = [ "devenv:processes:postgres" ];
  };

  enterTest = ''
    cargo fmt --check
    cargo clippy --workspace --all-targets -- -D warnings
    cargo test --workspace --lib --bins
    nixfmt --check $(git ls-files '*.nix')
    statix check $(git ls-files '*.nix')
    deadnix --fail $(git ls-files '*.nix')
    nix flake check
  '';
}
