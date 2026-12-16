{
  aws-lc,
  cacert,
  lib,
  pkg-config,
  rustPlatform,
}:
let
  version = (lib.importTOML ./Cargo.toml).workspace.package.version;
in
rustPlatform.buildRustPackage {
  pname = "runway";
  inherit version;

  # Only what the build reads, so a change to the README or a file under docs/
  # does not rebuild. The fixtures are here because the Worker's unit tests
  # include_str! them.
  src = lib.fileset.toSource {
    root = ./.;
    fileset = lib.fileset.unions [
      ./Cargo.toml
      ./Cargo.lock
      ./migrations
      ./.sqlx
      ./storage/Cargo.toml
      ./storage/src
      ./worker/Cargo.toml
      ./worker/src
      ./worker/tests/fixtures
      ./api/Cargo.toml
      ./api/src
      ./api/templates
      ./api/static
      ./bench/Cargo.toml
      ./bench/src
    ];
  };

  cargoLock.lockFile = ./Cargo.lock;

  # aws-lc-sys, through aws-sdk-s3, links nixpkgs' AWS-LC instead of building
  # its own copy: the build hook already asks for the system one.
  nativeBuildInputs = [ pkg-config ];
  buildInputs = [ aws-lc ];

  # The sqlx::query! macros read .sqlx, so the build needs no database. The
  # Worker's unit tests build an HTTP client, which reads the system's CA
  # certificates; the sandbox has none, so point it at cacert's bundle.
  env = {
    SQLX_OFFLINE = "true";
    AWS_LC_SYS_USE_SYSTEM = "1";
    SSL_CERT_FILE = "${cacert}/etc/ssl/certs/ca-bundle.crt";
  };

  # Only the unit tests: the end-to-end tests need Postgres and S3 and run in
  # `devenv test`.
  cargoTestFlags = [
    "--workspace"
    "--lib"
    "--bins"
  ];

  meta = {
    description = "Runway's Worker and API, on the catalogue's Postgres schema";
    license = lib.licenses.mit;
    mainProgram = "runway-worker";
  };
}
