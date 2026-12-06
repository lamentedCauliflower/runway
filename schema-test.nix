{
  coreutils,
  lib,
  postgresql_18,
  sqlx-cli,
  writeShellApplication,
}:
writeShellApplication {
  name = "schema-test";
  runtimeInputs = [
    postgresql_18
    sqlx-cli
    coreutils
  ];
  text = ''
    export RUNWAY_MIGRATIONS=${lib.escapeShellArg "${./migrations}"}
    export RUNWAY_TESTS=${lib.escapeShellArg "${./tests}"}
  ''
  + builtins.readFile ./scripts/schema-test.sh;
}
