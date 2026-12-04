# The NixOS module: the Worker as a hardened systemd service, with, on the
# same host by default, Postgres 18 and RustFS. The API joins it in the next
# ticket, and services.runway.admins and services.runway.clients after that.
{ self }:
{
  config,
  lib,
  pkgs,
  ...
}:
let
  cfg = config.services.runway;

  databaseName = "runway";

  # A humantime duration, such as `30s`, `6h`, `7d`, `1h30m` or `1h 30m`: one
  # or more integer spans of a unit humantime knows, at least one non-zero.
  # Fractions and the long unit names (`seconds`) are left to the Worker.
  durationType =
    lib.types.addCheck
      (lib.types.strMatching "[0-9]+(ns|us|ms|s|m|h|d|w)( *[0-9]+(ns|us|ms|s|m|h|d|w))*")
      (value: builtins.match ".*[1-9].*" value != null);

  # The Storage Budget: a whole number of bytes, or one with a suffix.
  storageBudgetType = lib.types.strMatching "[0-9]+(KB|MB|GB|TB|KiB|MiB|GiB|TiB)?";

  # The README's Worker defaults are production's: no Storage Budget, oldest
  # Season first.
  workerEnvironment = {
    RUNWAY_CRAWL_ORDER = cfg.worker.crawlOrder;
    RUNWAY_CRAWL_SEED = toString cfg.worker.crawlSeed;
    RUNWAY_CONCURRENCY = toString cfg.worker.concurrency;
    RUNWAY_REQUEST_TIMEOUT = cfg.worker.requestTimeout;
    RUNWAY_USER_AGENT = cfg.worker.userAgent;
    RUNWAY_FIRSTVIEW_BASE_URL = cfg.worker.firstViewBaseUrl;
    RUNWAY_MAX_ATTEMPTS = toString cfg.worker.maxAttempts;
    RUNWAY_BACKOFF_BASE = cfg.worker.backoffBase;
    RUNWAY_BACKOFF_CAP = cfg.worker.backoffCap;
    RUNWAY_LEASE_DURATION = cfg.worker.leaseDuration;
    RUNWAY_REFRESH_INTERVAL = cfg.worker.refreshInterval;
    RUNWAY_RECHECK_AGE = cfg.worker.recheckAge;
    RUNWAY_PROGRESS_INTERVAL = cfg.worker.progressInterval;
    RUNWAY_HEARTBEAT_INTERVAL = cfg.worker.heartbeatInterval;
    RUST_LOG = cfg.worker.logLevel;
  }
  // lib.optionalAttrs (cfg.worker.storageBudget != null) {
    RUNWAY_STORAGE_BUDGET = cfg.worker.storageBudget;
  };

  s3Environment = {
    RUNWAY_S3_ENDPOINT = cfg.s3.endpoint;
    RUNWAY_S3_REGION = cfg.s3.region;
    RUNWAY_S3_BUCKET = cfg.s3.bucket;
    RUNWAY_S3_ACCESS_KEY_ID = cfg.s3.accessKeyId;
  };

  # The binaries read secrets only from the environment, so the unit runs this
  # wrapper, which exports them from the credentials systemd hands over and
  # execs the Worker. It holds no secret itself.
  workerStart = pkgs.writeShellApplication {
    name = "runway-worker-start";
    text = ''
      export RUNWAY_S3_SECRET_ACCESS_KEY
      RUNWAY_S3_SECRET_ACCESS_KEY="$(cat "$CREDENTIALS_DIRECTORY/s3-secret")"
      exec ${lib.getExe cfg.package}
    '';
  };

  # RustFS takes its keys from a systemd EnvironmentFile, which is read before
  # any preStart runs, so a oneshot writes it from the Operator's secret file,
  # under /run and never in the store.
  rustfsEnvironmentFile = "/run/runway-rustfs/environment";
  rustfsEnvironment = pkgs.writeShellApplication {
    name = "runway-rustfs-environment";
    text = ''
      printf 'RUSTFS_ACCESS_KEY=%s\nRUSTFS_SECRET_KEY=%s\n' \
        ${lib.escapeShellArg cfg.s3.accessKeyId} \
        "$(cat ${lib.escapeShellArg cfg.s3.secretAccessKeyFile})" \
        > "$RUNTIME_DIRECTORY/environment"
    '';
  };
in
{
  options.services.runway = {
    package = lib.mkOption {
      type = lib.types.package;
      default = self.packages.${pkgs.stdenv.hostPlatform.system}.runway;
      defaultText = lib.literalExpression "runway.packages.\${system}.runway";
      description = "The runway package, holding `runway-worker` and `runway-api`.";
    };

    database.createLocally = lib.mkOption {
      type = lib.types.bool;
      default = true;
      description = ''
        Set up Postgres 18 on this host, with a `runway` database and role,
        and let the Worker connect over its Unix socket with peer
        authentication. The Worker's `DATABASE_URL` is always this host's
        socket: there is no option yet to point it at a Postgres elsewhere,
        so turning this off leaves the Worker without a database.
      '';
    };

    s3 = {
      createLocally = lib.mkOption {
        type = lib.types.bool;
        default = true;
        description = ''
          Set up RustFS on this host, on loopback only, and point the Worker
          at it. Turn it off to use S3 elsewhere.
        '';
      };

      port = lib.mkOption {
        type = lib.types.port;
        default = 9000;
        description = ''
          Port the local RustFS listens on, on 127.0.0.1 only.
        '';
      };

      endpoint = lib.mkOption {
        type = lib.types.nullOr lib.types.str;
        default = null;
        description = ''
          URL of the S3 service. Defaults to the local RustFS when
          `s3.createLocally` is on.
        '';
        example = "https://s3.example.com";
      };

      region = lib.mkOption {
        type = lib.types.str;
        default = "us-east-1";
        description = "S3 region.";
      };

      bucket = lib.mkOption {
        type = lib.types.str;
        default = "runway";
        description = "Bucket for the Renditions; the Worker creates it when it is missing.";
      };

      accessKeyId = lib.mkOption {
        type = lib.types.str;
        default = "runway";
        description = "S3 access key id. Not a secret.";
      };

      secretAccessKeyFile = lib.mkOption {
        type = lib.types.nullOr lib.types.str;
        default = null;
        description = ''
          Absolute path of a file holding the S3 secret key. It is handed to
          the Worker with `LoadCredential` and read by the local RustFS at run
          time: its value never enters the Nix store.
        '';
        example = "/run/keys/runway-s3-secret";
      };
    };

    worker = {
      enable = lib.mkEnableOption "the runway Worker as a hardened systemd service";

      storageBudget = lib.mkOption {
        type = lib.types.nullOr storageBudgetType;
        default = null;
        description = ''
          `RUNWAY_STORAGE_BUDGET`: cap on the bytes of Renditions, such as
          `10GB` or `500GiB`. `null`, the default, means no limit. An
          Admin-set Storage Budget overrides it.
        '';
        example = "50GB";
      };

      crawlOrder = lib.mkOption {
        type = lib.types.enum [
          "oldest"
          "random"
        ];
        default = "oldest";
        description = ''
          `RUNWAY_CRAWL_ORDER`: `oldest` takes the oldest Season first;
          `random` is the fixed order `crawlSeed` determines.
        '';
      };

      crawlSeed = lib.mkOption {
        type = lib.types.ints.unsigned;
        default = 0;
        description = ''
          `RUNWAY_CRAWL_SEED`: the seed of the `random` Crawl Order. `oldest`
          ignores it. Nix integers stop at 2^63-1, so the README's upper half
          of the seed's range cannot be written here.
        '';
      };

      concurrency = lib.mkOption {
        type = lib.types.ints.positive;
        default = 8;
        description = "`RUNWAY_CONCURRENCY`: most requests in flight to the Source, and the tasks each pool runs.";
      };

      requestTimeout = lib.mkOption {
        type = durationType;
        default = "30s";
        description = "`RUNWAY_REQUEST_TIMEOUT`: how long one request to the Source may take.";
      };

      userAgent = lib.mkOption {
        type = lib.types.str;
        default = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/159.0.0.0 Safari/537.36";
        description = "`RUNWAY_USER_AGENT`: the User-Agent of every request to the Source.";
      };

      firstViewBaseUrl = lib.mkOption {
        type = lib.types.str;
        default = "https://www.firstview.com";
        description = "`RUNWAY_FIRSTVIEW_BASE_URL`: firstVIEW's address.";
        example = "http://127.0.0.1:9090";
      };

      maxAttempts = lib.mkOption {
        type = lib.types.ints.positive;
        default = 5;
        description = "`RUNWAY_MAX_ATTEMPTS`: tries of one unit before it is marked failed.";
      };

      backoffBase = lib.mkOption {
        type = durationType;
        default = "1s";
        description = "`RUNWAY_BACKOFF_BASE`: base of the retry backoff and of the pause after push-back.";
      };

      backoffCap = lib.mkOption {
        type = durationType;
        default = "5m";
        description = "`RUNWAY_BACKOFF_CAP`: the most the retry backoff or the pause after push-back may grow to.";
      };

      leaseDuration = lib.mkOption {
        type = durationType;
        default = "5m";
        description = "`RUNWAY_LEASE_DURATION`: how long a claimed unit stays leased before another claim may take it.";
      };

      refreshInterval = lib.mkOption {
        type = durationType;
        default = "6h";
        description = "`RUNWAY_REFRESH_INTERVAL`: how long Fetch and the Image downloads run before the next Refresh.";
      };

      recheckAge = lib.mkOption {
        type = durationType;
        default = "7d";
        description = "`RUNWAY_RECHECK_AGE`: how old an Image Collection's last check must be for a Refresh to enqueue a Recheck.";
      };

      progressInterval = lib.mkOption {
        type = durationType;
        default = "60s";
        description = "`RUNWAY_PROGRESS_INTERVAL`: how often the Worker logs a progress line.";
      };

      heartbeatInterval = lib.mkOption {
        type = durationType;
        default = "5s";
        description = "`RUNWAY_HEARTBEAT_INTERVAL`: how often the Worker writes its Heartbeat to Postgres.";
      };

      logLevel = lib.mkOption {
        type = lib.types.str;
        default = "info";
        description = "`RUST_LOG`: the log filter, in `EnvFilter` syntax, such as `warn` or `runway_worker=debug`.";
      };
    };
  };

  config = lib.mkMerge [
    (lib.mkIf cfg.worker.enable {
      assertions = [
        {
          assertion = cfg.s3.secretAccessKeyFile != null;
          message = ''
            services.runway.s3.secretAccessKeyFile must name the file that
            holds the S3 secret key. It is read at run time, so its value
            never enters the Nix store.
          '';
        }
        {
          assertion = cfg.s3.secretAccessKeyFile == null || lib.hasPrefix "/" cfg.s3.secretAccessKeyFile;
          message = "services.runway.s3.secretAccessKeyFile must be an absolute path.";
        }
        {
          assertion = cfg.s3.endpoint != null;
          message = ''
            services.runway.s3.endpoint must be set: it has no default when
            services.runway.s3.createLocally is off.
          '';
        }
      ];
    })

    # The local services are the Worker's defaults; importing the module alone
    # turns none of them on.
    (lib.mkIf (cfg.worker.enable && cfg.database.createLocally) {
      services.postgresql = {
        enable = true;
        package = pkgs.postgresql_18;
        ensureDatabases = [ databaseName ];
        ensureUsers = [
          {
            name = databaseName;
            ensureDBOwnership = true;
          }
        ];
      };
    })

    (lib.mkIf (cfg.worker.enable && cfg.s3.createLocally) {
      services.runway.s3.endpoint = lib.mkDefault "http://127.0.0.1:${toString cfg.s3.port}";

      services.rustfs = {
        enable = true;
        environmentFile = rustfsEnvironmentFile;
        settings = {
          RUSTFS_ADDRESS = "127.0.0.1:${toString cfg.s3.port}";
          RUSTFS_CONSOLE_ENABLE = "false";
        };
      };

      systemd.services.runway-rustfs-environment = {
        description = "Runway's RustFS environment file, holding the S3 keys";
        before = [ "rustfs.service" ];
        requiredBy = [ "rustfs.service" ];
        serviceConfig = {
          Type = "oneshot";
          RemainAfterExit = true;
          RuntimeDirectory = "runway-rustfs";
          UMask = "0077";
          ExecStart = lib.getExe rustfsEnvironment;
        };
      };
    })

    (lib.mkIf cfg.worker.enable {
      systemd.services.runway-worker = {
        description = "Runway Worker";
        wantedBy = [ "multi-user.target" ];
        wants = [
          "network-online.target"
        ]
        ++ lib.optional cfg.database.createLocally "postgresql.service"
        ++ lib.optional cfg.s3.createLocally "rustfs.service";
        after = [
          "network-online.target"
        ]
        ++ lib.optional cfg.database.createLocally "postgresql.service"
        ++ lib.optional cfg.s3.createLocally "rustfs.service";

        environment = {
          # Locally the Worker connects over Postgres's Unix socket with peer
          # authentication, as the OS user `runway`: no password, no secret.
          DATABASE_URL = "postgres:///${databaseName}?host=/run/postgresql&user=${databaseName}";
        }
        // workerEnvironment
        // s3Environment;

        serviceConfig = {
          Type = "simple";
          # A dynamic user named `runway`, so peer authentication maps it to
          # the `runway` role, and nothing persists on disk.
          DynamicUser = true;
          User = databaseName;
          Group = databaseName;
          ExecStart = lib.getExe workerStart;
          LoadCredential = [ "s3-secret:${cfg.s3.secretAccessKeyFile}" ];
          Restart = "on-failure";
          RestartSec = "5s";

          NoNewPrivileges = true;
          ProtectSystem = "strict";
          ProtectHome = true;
          PrivateTmp = true;
          PrivateDevices = true;
          ProtectClock = true;
          ProtectKernelTunables = true;
          ProtectKernelModules = true;
          ProtectControlGroups = true;
          RestrictSUIDSGID = true;
          RestrictRealtime = true;
          LockPersonality = true;
          RestrictNamespaces = true;
        };
      };
    })
  ];
}
