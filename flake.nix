{
  description = "Runway: the catalogue's Postgres schema as sqlx migrations, and its test harness";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";

  outputs =
    { self, nixpkgs }:
    let
      systems = [
        "x86_64-linux"
        "aarch64-linux"
      ];
      forEachSystem = f: nixpkgs.lib.genAttrs systems (system: f nixpkgs.legacyPackages.${system} system);
    in
    {
      packages = forEachSystem (
        pkgs: _system: rec {
          schema-test = pkgs.writeShellApplication {
            name = "schema-test";
            runtimeInputs = [ pkgs.sqlx-cli pkgs.coreutils pkgs.diffutils ];
            text = ''
              export RUNWAY_MIGRATIONS="${./migrations}"
              export RUNWAY_TESTS="${./tests}"
              export RUNWAY_UPGRADE="${./scripts/upgrade}"
            '' + builtins.readFile ./scripts/schema-test.sh;
          };
          default = schema-test;
        }
      );

      apps = forEachSystem (
        _pkgs: system: {
          default = {
            type = "app";
            program = "${self.packages.${system}.default}/bin/schema-test";
          };
        }
      );

      devShells = forEachSystem (
        pkgs: _system: {
          default = pkgs.mkShell {
            packages = [
              pkgs.cargo
              pkgs.clippy
              pkgs.rustc
              pkgs.rustfmt
              pkgs.sqlx-cli
            ];
          };
        }
      );
    };
}
