# The NixOS module: the Worker and the API as hardened systemd services, with,
# on the same host by default, Postgres 18 and RustFS, a command to create an
# Admin, and the Admins, Clients and keys the host declares for `runway-api`
# to reconcile at every start.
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

  # Either service brings the local stack it needs.
  stackEnabled = cfg.worker.enable || cfg.api.enable;

  localServices =
    lib.optional cfg.database.createLocally "postgresql.service"
    ++ lib.optional cfg.s3.createLocally "rustfs.service";

  # A humantime duration, such as `30s`, `6h`, `7d`, `1h30m` or `1h 30m`: one
  # or more integer spans of a unit humantime knows, at least one non-zero.
  # Fractions and the long unit names (`seconds`) are left to the binaries.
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

  # Locally both services connect over Postgres's Unix socket with peer
  # authentication, as the OS user `runway`: no password, no secret. An
  # external database's URL may hold a password, so it is read at run time
  # from the Operator's file through a credential, not from the environment.
  databaseEnvironment = lib.optionalAttrs cfg.database.createLocally {
    DATABASE_URL = "postgres:///${databaseName}?host=/run/postgresql&user=${databaseName}";
  };

  # The credentials every unit and the administrative command take from the
  # Operator's files. Their values never enter the Nix store.
  credentials = [
    "s3-secret:${cfg.s3.secretAccessKeyFile}"
  ]
  ++ lib.optional (
    !cfg.database.createLocally && cfg.database.urlFile != null
  ) "database-url:${cfg.database.urlFile}";

  # The login and Client name formats of the schema (0008, 0009).
  loginPattern = "[a-z][a-z0-9._-]{0,62}";
  clientNamePattern = "[a-z][a-z0-9_-]{0,62}";

  # One assertion per declared record and file, so the message names exactly
  # the option to fix.
  declaredAssertions =
    lib.concatLists (
      lib.mapAttrsToList (login: admin: [
        {
          assertion = builtins.match loginPattern login != null;
          message = "services.runway.admins.${login}: a login is one lower-case letter, then up to 62 of a-z, 0-9, '.', '_' or '-'.";
        }
        {
          assertion = lib.hasPrefix "/" admin.passwordFile;
          message = "services.runway.admins.${login}.passwordFile must be an absolute path given as a string, so the password is read at run time and never enters the Nix store.";
        }
      ]) cfg.admins
    )
    ++ lib.concatLists (
      lib.mapAttrsToList (
        name: client:
        [
          {
            assertion = builtins.match clientNamePattern name != null;
            message = "services.runway.clients.${name}: a Client name is one lower-case letter, then up to 62 of a-z, 0-9, '_' or '-'.";
          }
        ]
        ++ lib.imap0 (index: file: {
          assertion = lib.hasPrefix "/" file;
          message = "services.runway.clients.${name}.keyFiles.${toString index} must be an absolute path given as a string, so the key is read at run time and never enters the Nix store.";
        }) client.keyFiles
      ) cfg.clients
    );

  # The declaration `runway-api` reconciles: logins, Client names and the
  # credential IDs of their secrets, never a secret. The store may hold it.
  declared = (pkgs.formats.json { }).generate "runway-declared.json" {
    admins = lib.mapAttrs (login: _: {
      passwordCredential = "admin-password.${login}";
    }) cfg.admins;
    clients = lib.mapAttrs (name: client: {
      keyCredentials = lib.imap0 (index: _: "client-key.${name}.${toString index}") client.keyFiles;
    }) cfg.clients;
  };

  # One `LoadCredential` per declared file, for the API's unit alone.
  declaredCredentials =
    lib.concatLists (
      lib.mapAttrsToList (login: admin: [
        "admin-password.${login}:${admin.passwordFile}"
      ]) cfg.admins
    )
    ++ lib.concatLists (
      lib.mapAttrsToList (
        name: client:
        lib.imap0 (index: file: "client-key.${name}.${toString index}:${file}") client.keyFiles
      ) cfg.clients
    );

  # The README's `runway-api` settings that belong to the API alone. Unlike
  # the binary, the module listens on loopback by default.
  apiEnvironment = {
    RUNWAY_API_LISTEN = cfg.api.listen;
    RUNWAY_API_PUBLIC_URL = cfg.api.publicUrl;
    RUNWAY_API_CORS_ORIGINS = lib.concatStringsSep "," cfg.api.corsOrigins;
    RUNWAY_ADMIN_LISTEN = cfg.api.adminListen;
    RUNWAY_ADMIN_SESSION_LIFETIME = cfg.api.sessionLifetime;
    RUNWAY_WORKER_DOWN_AFTER = cfg.api.workerDownAfter;
    RUST_LOG = cfg.api.logLevel;
  };

  apiServiceEnvironment = databaseEnvironment // apiEnvironment // s3Environment;

  # The hardening shared by both units and the transient `create-admin` unit.
  hardening = {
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

  # The binaries read secrets only from the environment, so each unit and the
  # administrative command run this wrapper, which exports them from the
  # credentials systemd hands over and execs the binary. It holds no secret.
  credentialedStart =
    binary:
    pkgs.writeShellApplication {
      name = "runway-${binary}-start";
      runtimeInputs = [ pkgs.coreutils ];
      text = ''
        export RUNWAY_S3_SECRET_ACCESS_KEY
        RUNWAY_S3_SECRET_ACCESS_KEY="$(cat "$CREDENTIALS_DIRECTORY/s3-secret")"
      ''
      + lib.optionalString (!cfg.database.createLocally) ''
        export DATABASE_URL
        DATABASE_URL="$(cat "$CREDENTIALS_DIRECTORY/database-url")"
      ''
      + ''
        exec ${lib.getExe' cfg.package binary} "$@"
      '';
    };

  workerStart = credentialedStart "runway-worker";
  apiStart = credentialedStart "runway-api";

  systemdValue =
    value:
    if value == true then
      "yes"
    else if value == false then
      "no"
    else
      toString value;

  # systemd reads one `--property=NAME=VALUE` as one value: a `LoadCredential`
  # takes one `ID:PATH` per flag, so a list setting needs a flag per element.
  systemdProperties =
    properties:
    lib.concatMapStringsSep " " (
      name:
      lib.concatMapStringsSep " " (
        value: "--property=${lib.escapeShellArg "${name}=${systemdValue value}"}"
      ) (lib.toList properties.${name})
    ) (lib.attrNames properties);

  environmentFlags =
    environment:
    lib.concatMapStringsSep " " (
      name: "--setenv=${lib.escapeShellArg "${name}=${toString environment.${name}}"}"
    ) (lib.attrNames environment);

  # `runway-api create-admin` reads the API's settings, connects as the OS
  # user `runway` for peer authentication and needs the S3 credential, so the
  # command runs it as a transient service with the same user, environment,
  # credential and hardening. `--pipe` gives it the password on stdin.
  createAdmin = pkgs.writeShellApplication {
    name = "runway-create-admin";
    runtimeInputs = [ pkgs.coreutils ];
    text = ''
      if [ "$(id -u)" -ne 0 ]; then
        echo "runway-create-admin must run as root" >&2
        exit 1
      fi
      exec ${lib.getExe' config.systemd.package "systemd-run"} \
        --quiet --pipe --wait --collect \
        --description=${lib.escapeShellArg "Runway: create an Admin"} \
        ${
          systemdProperties (
            {
              DynamicUser = true;
              User = databaseName;
              Group = databaseName;
              LoadCredential = credentials;
            }
            // hardening
          )
        } \
        ${environmentFlags apiServiceEnvironment} \
        ${lib.getExe apiStart} create-admin "$@"
    '';
  };

  # RustFS takes its keys from a systemd EnvironmentFile, which is read before
  # any preStart runs, so a oneshot writes it from the Operator's secret file,
  # under /run and never in the store.
  rustfsEnvironmentFile = "/run/runway-rustfs/environment";
  rustfsEnvironment = pkgs.writeShellApplication {
    name = "runway-rustfs-environment";
    runtimeInputs = [ pkgs.coreutils ];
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

    database = {
      createLocally = lib.mkOption {
        type = lib.types.bool;
        default = true;
        description = ''
          Set up Postgres 18 on this host, with a `runway` database and role,
          and let the services connect over its Unix socket with peer
          authentication. Turn it off to use a Postgres elsewhere, whose
          `DATABASE_URL` the services read from `database.urlFile`.
        '';
      };

      urlFile = lib.mkOption {
        type = lib.types.nullOr lib.types.str;
        default = null;
        description = ''
          Absolute path of a file holding the `DATABASE_URL` to use when
          `database.createLocally` is off. It may hold a password, so it is
          handed to the services with `LoadCredential` and read at run time:
          its value never enters the Nix store.
        '';
        example = "/run/keys/runway-database-url";
      };
    };

    s3 = {
      createLocally = lib.mkOption {
        type = lib.types.bool;
        default = true;
        description = ''
          Set up RustFS on this host, on loopback only, and point the
          services at it. Turn it off to use S3 elsewhere.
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
        description = "Bucket for the Renditions; the services create it when it is missing.";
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
          the services with `LoadCredential` and read by the local RustFS at run
          time: its value never enters the Nix store.
        '';
        example = "/run/keys/runway-s3-secret";
      };
    };

    admins = lib.mkOption {
      type = lib.types.attrsOf (
        lib.types.submodule {
          options.passwordFile = lib.mkOption {
            type = lib.types.str;
            description = ''
              Absolute path, given as a string, of the file holding this
              Admin's password. It is handed to `runway-api` with
              `LoadCredential` and read at run time: its value never enters
              the Nix store. Never a Nix path literal.
            '';
            example = "/run/agenix/runway-alice";
          };
        }
      );
      default = { };
      description = ''
        The Admins this host declares, keyed by login, reconciled by
        `runway-api` at every start: each is created or enabled, and its
        password replaced when its file no longer verifies. An Admin whose
        login leaves this set is disabled at the next start.
      '';
      example = {
        alice.passwordFile = "/run/agenix/runway-alice";
      };
    };

    clients = lib.mkOption {
      type = lib.types.attrsOf (
        lib.types.submodule {
          options.keyFiles = lib.mkOption {
            type = lib.types.listOf lib.types.str;
            default = [ ];
            description = ''
              Absolute paths, given as strings, of the files each holding one
              API key of this Client. They are handed to `runway-api` with
              `LoadCredential` and read at run time: their values never enter
              the Nix store. Never Nix path literals.
            '';
            example = [ "/run/agenix/runway-frontend-key" ];
          };
        }
      );
      default = { };
      description = ''
        The Clients this host declares, keyed by Client name, reconciled by
        `runway-api` at every start: each is registered and each key of its
        files is issued. A key whose file leaves this set is revoked at the
        next start, and a Client whose name leaves it stays registered.
      '';
      example = {
        frontend.keyFiles = [ "/run/agenix/runway-frontend-key" ];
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

    api = {
      enable = lib.mkEnableOption "the runway API as a hardened systemd service";

      listen = lib.mkOption {
        type = lib.types.str;
        default = "127.0.0.1:8080";
        description = ''
          `RUNWAY_API_LISTEN`: `host:port` the Catalogue API listens on. The
          module, unlike the binary, listens on loopback only by default; no
          option opens the firewall.
        '';
        example = "0.0.0.0:8080";
      };

      publicUrl = lib.mkOption {
        type = lib.types.str;
        default = "http://127.0.0.1:8080";
        description = "`RUNWAY_API_PUBLIC_URL`: the absolute URL Clients reach the Catalogue API at. Set it in production.";
        example = "https://api.example.com";
      };

      corsOrigins = lib.mkOption {
        type = lib.types.listOf lib.types.str;
        default = [ ];
        description = "`RUNWAY_API_CORS_ORIGINS`: the `http` or `https` origins a browser may call the Catalogue API from, with no credentials.";
        example = [ "https://app.example.com" ];
      };

      adminListen = lib.mkOption {
        type = lib.types.str;
        default = "127.0.0.1:8081";
        description = "`RUNWAY_ADMIN_LISTEN`: `host:port` the Admin Console listens on. The module, unlike the binary, listens on loopback only by default.";
        example = "0.0.0.0:8081";
      };

      sessionLifetime = lib.mkOption {
        type = durationType;
        default = "12h";
        description = "`RUNWAY_ADMIN_SESSION_LIFETIME`: how long an Admin's session stays live after sign-in.";
      };

      workerDownAfter = lib.mkOption {
        type = durationType;
        default = "30s";
        description = "`RUNWAY_WORKER_DOWN_AFTER`: how old a Worker's last Heartbeat may be before the Console marks it down. Keep it longer than the Worker's `heartbeatInterval`.";
      };

      logLevel = lib.mkOption {
        type = lib.types.str;
        default = "info";
        description = "`RUST_LOG`: the log filter, in `EnvFilter` syntax, such as `warn` or `runway_api=debug`.";
      };
    };
  };

  config = lib.mkMerge [
    (lib.mkIf stackEnabled {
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
        {
          assertion = cfg.database.createLocally || cfg.database.urlFile != null;
          message = ''
            services.runway.database.urlFile must name the file that holds
            the DATABASE_URL when services.runway.database.createLocally is
            off.
          '';
        }
        {
          assertion = cfg.database.urlFile == null || lib.hasPrefix "/" cfg.database.urlFile;
          message = "services.runway.database.urlFile must be an absolute path.";
        }
      ];
    })

    # The local services are the services' defaults; importing the module alone
    # turns none of them on.
    (lib.mkIf (stackEnabled && cfg.database.createLocally) {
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

    (lib.mkIf (stackEnabled && cfg.s3.createLocally) {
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
        wants = [ "network-online.target" ] ++ localServices;
        after = [ "network-online.target" ] ++ localServices;

        environment = databaseEnvironment // workerEnvironment // s3Environment;

        serviceConfig = {
          Type = "simple";
          # A dynamic user named `runway`, so peer authentication maps it to
          # the `runway` role, and nothing persists on disk.
          DynamicUser = true;
          User = databaseName;
          Group = databaseName;
          ExecStart = lib.getExe workerStart;
          LoadCredential = credentials;
          Restart = "on-failure";
          RestartSec = "5s";
        }
        // hardening;
      };
    })

    (lib.mkIf cfg.api.enable {
      assertions = declaredAssertions;

      environment.systemPackages = [ createAdmin ];

      systemd.services.runway-api = {
        description = "Runway API";
        wantedBy = [ "multi-user.target" ];
        wants = [ "network-online.target" ] ++ localServices;
        after = [ "network-online.target" ] ++ localServices;

        # The file is always written, even with nothing declared, so the
        # last Admin or Client removed from the configuration is disabled or
        # revoked at the next start.
        environment = apiServiceEnvironment // {
          RUNWAY_API_DECLARED_FILE = "${declared}";
        };

        serviceConfig = {
          Type = "simple";
          DynamicUser = true;
          User = databaseName;
          Group = databaseName;
          ExecStart = lib.getExe apiStart;
          LoadCredential = credentials ++ declaredCredentials;
          Restart = "on-failure";
          RestartSec = "5s";
        }
        // hardening;
      };
    })
  ];
}
