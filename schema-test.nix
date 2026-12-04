{ pkgs }:
pkgs.writeShellApplication {
  name = "schema-test";
  runtimeInputs = [
    pkgs.postgresql_18
    pkgs.sqlx-cli
    pkgs.coreutils
  ];
  text = ''
    export RUNWAY_MIGRATIONS="${./migrations}"
    export RUNWAY_TESTS="${./tests}"
  ''
  + builtins.readFile ./scripts/schema-test.sh;
}
