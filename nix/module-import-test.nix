# Importing the module alone must change nothing: no Postgres, no RustFS, no
# Worker or API, no assertion. The local stack follows either service's enable.
{
  lib,
  pkgs,
  self,
}:
let
  # Enough of a host to evaluate its toplevel, and so its assertions.
  host =
    extra:
    (pkgs.nixos (
      lib.recursiveUpdate {
        imports = [ self.nixosModules.default ];
        system.stateVersion = "25.11";
        fileSystems."/".device = "/dev/null";
        fileSystems."/".fsType = "ext4";
        boot.loader.grub.devices = [ "/dev/sda" ];
      } extra
    )).config;

  bare = host { };

  # An API-only host takes the module's loopback defaults, brings the local
  # stack with it, and opens no firewall port.
  api = host {
    services.runway = {
      api.enable = true;
      s3.secretAccessKeyFile = "/run/keys/runway-s3-secret";
    };
  };

  # Both services external: no local Postgres or RustFS, and both units take
  # their secrets through credentials.
  external = host {
    services.runway = {
      worker.enable = true;
      api.enable = true;
      database = {
        createLocally = false;
        urlFile = "/run/keys/runway-database-url";
      };
      s3 = {
        createLocally = false;
        endpoint = "https://s3.example.com";
        secretAccessKeyFile = "/run/keys/runway-s3-secret";
      };
    };
  };

  # An external database with no URL file, and an external S3 with no
  # endpoint: both must fail evaluation.
  missingDatabaseUrlFile = host {
    services.runway = {
      worker.enable = true;
      database.createLocally = false;
      s3.secretAccessKeyFile = "/run/keys/runway-s3-secret";
    };
  };

  missingS3Endpoint = host {
    services.runway = {
      worker.enable = true;
      s3 = {
        createLocally = false;
        secretAccessKeyFile = "/run/keys/runway-s3-secret";
      };
    };
  };

  # A host declaring one Admin and one Client with two keys: the module writes
  # the JSON `runway-api` reads and hands each file over as a credential.
  declaring = host {
    services.runway = {
      worker.enable = true;
      api.enable = true;
      s3.secretAccessKeyFile = "/run/keys/runway-s3-secret";
      admins.alice.passwordFile = "/run/keys/runway-alice";
      clients.frontend.keyFiles = [
        "/run/keys/runway-frontend-0"
        "/run/keys/runway-frontend-1"
      ];
    };
  };

  # Impossible declarations: a bad login, a bad Client name and a relative
  # path must each fail evaluation, naming the option.
  badAdminLogin = host {
    services.runway = {
      api.enable = true;
      s3.secretAccessKeyFile = "/run/keys/runway-s3-secret";
      admins.Alice.passwordFile = "/run/keys/runway-alice";
    };
  };

  badClientName = host {
    services.runway = {
      api.enable = true;
      s3.secretAccessKeyFile = "/run/keys/runway-s3-secret";
      clients.Frontend.keyFiles = [ "/run/keys/runway-frontend" ];
    };
  };

  relativeAdminPasswordFile = host {
    services.runway = {
      api.enable = true;
      s3.secretAccessKeyFile = "/run/keys/runway-s3-secret";
      admins.alice.passwordFile = "runway-alice";
    };
  };

  relativeClientKeyFile = host {
    services.runway = {
      api.enable = true;
      s3.secretAccessKeyFile = "/run/keys/runway-s3-secret";
      clients.frontend.keyFiles = [ "runway-frontend" ];
    };
  };

  hasCredential =
    unit: name:
    lib.any (credential: lib.hasPrefix "${name}:" credential) unit.serviceConfig.LoadCredential;

  failsWith =
    config: option:
    !(builtins.tryEval config.system.build.toplevel.drvPath).success
    && lib.any (
      assertion: !assertion.assertion && lib.hasInfix option assertion.message
    ) config.assertions;

  createAdmin = lib.findFirst (
    package: package.name == "runway-create-admin"
  ) (throw "the API enabled no runway-create-admin command") external.environment.systemPackages;

  # The external mode's wrapper scripts are new code; referencing them builds
  # them, and their build runs shellcheck over the credential reads. A file in
  # `buildInputs` would be sourced by the stdenv, so the paths go in the text.
  externalScripts = [
    external.systemd.services.runway-worker.serviceConfig.ExecStart
    external.systemd.services.runway-api.serviceConfig.ExecStart
    "${createAdmin}/bin/runway-create-admin"
  ];

  loadCredentialFlag = credential: "--property=${lib.escapeShellArg "LoadCredential=${credential}"}";

  # The declaration the module writes, as `runway-api` parses it.
  declaration =
    config:
    builtins.fromJSON (
      builtins.readFile config.systemd.services.runway-api.environment.RUNWAY_API_DECLARED_FILE
    );
in
assert lib.assertMsg (!bare.services.postgresql.enable) "importing the module enabled Postgres";
assert lib.assertMsg (!bare.services.rustfs.enable) "importing the module enabled RustFS";
assert lib.assertMsg (
  !(bare.systemd.services ? runway-worker)
) "importing the module enabled the Worker";
assert lib.assertMsg (lib.isDerivation bare.system.build.toplevel)
  "importing the module alone must evaluate";
assert lib.assertMsg (
  api.services.runway.api.listen == "127.0.0.1:8080"
) "the Catalogue API does not default to loopback";
assert lib.assertMsg (
  api.services.runway.api.adminListen == "127.0.0.1:8081"
) "the Admin Console does not default to loopback";
assert lib.assertMsg api.services.postgresql.enable
  "an API-only host did not get the local Postgres";
assert lib.assertMsg api.services.rustfs.enable "an API-only host did not get the local RustFS";
assert lib.assertMsg (
  api.networking.firewall.allowedTCPPorts == [ ]
) "the module opened a firewall TCP port";
assert lib.assertMsg (
  api.networking.firewall.allowedTCPPortRanges == [ ]
) "the module opened a firewall TCP port range";
assert lib.assertMsg (lib.isDerivation api.system.build.toplevel) "an API-only host must evaluate";

# Both services external: neither local service is configured, and each unit
# takes the database URL and the S3 secret as credentials.
assert lib.assertMsg (
  !external.services.postgresql.enable
) "an external database still enabled the local Postgres";
assert lib.assertMsg (
  !external.services.rustfs.enable
) "an external S3 still enabled the local RustFS";
assert lib.assertMsg (
  !(external.systemd.services ? runway-rustfs-environment)
) "an external S3 still set up the local RustFS environment file";
assert lib.assertMsg (hasCredential external.systemd.services.runway-worker "database-url")
  "the Worker did not take its DATABASE_URL as a credential";
assert lib.assertMsg (hasCredential external.systemd.services.runway-worker "s3-secret")
  "the Worker did not take its S3 secret as a credential";
assert lib.assertMsg (hasCredential external.systemd.services.runway-api "database-url")
  "the API did not take its DATABASE_URL as a credential";
assert lib.assertMsg (hasCredential external.systemd.services.runway-api "s3-secret")
  "the API did not take its S3 secret as a credential";
assert lib.assertMsg (
  !(external.systemd.services.runway-worker.environment ? DATABASE_URL)
) "the Worker set DATABASE_URL in its environment instead of reading the credential";
assert lib.assertMsg (
  !(external.systemd.services.runway-api.environment ? DATABASE_URL)
) "the API set DATABASE_URL in its environment instead of reading the credential";
assert lib.assertMsg (lib.all
  (
    unit:
    unit.environment.RUNWAY_S3_ENDPOINT == "https://s3.example.com"
    && unit.environment.RUNWAY_S3_REGION == "us-east-1"
    && unit.environment.RUNWAY_S3_BUCKET == "runway"
    && unit.environment.RUNWAY_S3_ACCESS_KEY_ID == "runway"
  )
  [
    external.systemd.services.runway-worker
    external.systemd.services.runway-api
  ]
) "a unit did not use the configured external S3";
assert lib.assertMsg (
  !(lib.elem "postgresql.service" external.systemd.services.runway-worker.wants)
  && !(lib.elem "rustfs.service" external.systemd.services.runway-worker.wants)
  && !(lib.elem "postgresql.service" external.systemd.services.runway-worker.after)
  && !(lib.elem "rustfs.service" external.systemd.services.runway-worker.after)
) "the Worker orders after a local service the host does not run";
assert lib.assertMsg (
  !(lib.elem "postgresql.service" external.systemd.services.runway-api.wants)
  && !(lib.elem "rustfs.service" external.systemd.services.runway-api.wants)
  && !(lib.elem "postgresql.service" external.systemd.services.runway-api.after)
  && !(lib.elem "rustfs.service" external.systemd.services.runway-api.after)
) "the API orders after a local service the host does not run";
assert lib.assertMsg (lib.isDerivation external.system.build.toplevel)
  "a host with both services external must evaluate";

# Impossible combinations fail evaluation, naming the option.
assert lib.assertMsg (failsWith missingDatabaseUrlFile "services.runway.database.urlFile")
  "an external database with no urlFile must fail its assertion, naming the option";
assert lib.assertMsg (failsWith missingS3Endpoint "services.runway.s3.endpoint")
  "an external S3 with no endpoint must fail its assertion, naming the option";

# Declared Admins, Clients and keys: the JSON holds logins, Client names and
# credential IDs only, and every declared file reaches the API's unit as its
# own credential.
assert lib.assertMsg (
  (declaration declaring).admins.alice.passwordCredential == "admin-password.alice"
) "the declaration file does not name alice's password credential";
assert lib.assertMsg (
  (declaration declaring).clients.frontend.keyCredentials == [
    "client-key.frontend.0"
    "client-key.frontend.1"
  ]
) "the declaration file does not name frontend's key credentials in keyFiles order";
assert lib.assertMsg (
  (declaration api) == {
    admins = { };
    clients = { };
  }
) "an API host with nothing declared must still write the declaration file";
assert lib.assertMsg (hasCredential declaring.systemd.services.runway-api "admin-password.alice")
  "the API did not take the declared Admin's password as a credential";
assert lib.assertMsg (hasCredential declaring.systemd.services.runway-api "client-key.frontend.0")
  "the API did not take the declared Client's first key as a credential";
assert lib.assertMsg (hasCredential declaring.systemd.services.runway-api "client-key.frontend.1")
  "the API did not take the declared Client's second key as a credential";
assert lib.assertMsg (
  !(hasCredential declaring.systemd.services.runway-api "admin-password.nobody")
) "the API took a credential for an Admin nobody declared";
assert lib.assertMsg (
  !(hasCredential declaring.systemd.services.runway-worker "admin-password.alice")
  && !(hasCredential declaring.systemd.services.runway-worker "client-key.frontend.0")
) "the Worker took a declared Admin's or Client's credential";
assert lib.assertMsg (
  !(declaring.systemd.services.runway-worker.environment ? RUNWAY_API_DECLARED_FILE)
) "the Worker set RUNWAY_API_DECLARED_FILE, which is the API's alone";

assert lib.assertMsg (failsWith badAdminLogin "services.runway.admins")
  "a bad Admin login must fail its assertion, naming the option";
assert lib.assertMsg (failsWith badClientName "services.runway.clients")
  "a bad Client name must fail its assertion, naming the option";
assert lib.assertMsg
  (failsWith relativeAdminPasswordFile "services.runway.admins.alice.passwordFile")
  "a relative Admin password file must fail its assertion, naming the option";
assert lib.assertMsg (failsWith relativeClientKeyFile "services.runway.clients.frontend.keyFiles")
  "a relative Client key file must fail its assertion, naming the option";

# systemd reads one `LoadCredential=` assignment as one `ID:PATH`, so the
# transient `create-admin` unit needs one flag per credential: joined, the
# second is read as part of the first's path, and neither can be loaded.
assert lib.assertMsg
  (lib.hasInfix (loadCredentialFlag "s3-secret:/run/keys/runway-s3-secret") createAdmin.text)
  "the create-admin command does not pass the S3 secret as its own LoadCredential";
assert lib.assertMsg
  (lib.hasInfix (loadCredentialFlag "database-url:/run/keys/runway-database-url") createAdmin.text)
  "the create-admin command does not pass the database URL as its own LoadCredential";

pkgs.runCommand "runway-module-import" { } ''
  ${lib.concatMapStringsSep "\n" (script: "test -x ${script}") externalScripts}
  touch $out
''
