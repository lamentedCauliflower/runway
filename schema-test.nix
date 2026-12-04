{ pkgs }:
pkgs.writeShellApplication {
  name = "schema-test";
  runtimeInputs = [
    pkgs.sqlx-cli
    pkgs.coreutils
    pkgs.diffutils
  ];
  text = ''
    export RUNWAY_MIGRATIONS="${./migrations}"
    export RUNWAY_TESTS="${./tests}"
    export RUNWAY_UPGRADE="${./scripts/upgrade}"
  ''
  + builtins.readFile ./scripts/schema-test.sh;
}
