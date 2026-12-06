{
  description = "Runway: the catalogue's Postgres schema as sqlx migrations, the Worker, runway-api and the schema harness";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";

  outputs =
    { self, nixpkgs }:
    let
      inherit (nixpkgs) lib;
      systems = [
        "x86_64-linux"
        "aarch64-linux"
      ];
      forEachSystem = f: lib.genAttrs systems (system: f nixpkgs.legacyPackages.${system} system);
    in
    {
      overlays.default = final: _prev: {
        runway = final.callPackage ./package.nix { };
      };

      nixosModules.default = import ./nix/module.nix { inherit self; };

      packages = forEachSystem (
        pkgs: _system:
        let
          runway = pkgs.callPackage ./package.nix { };
        in
        {
          inherit runway;
          default = runway;
          schema-test = pkgs.callPackage ./schema-test.nix { };
        }
      );

      formatter = forEachSystem (pkgs: _system: pkgs.nixfmt-tree);

      checks = forEachSystem (
        pkgs: _system: {
          nixos-worker = import ./nix/vm-test.nix { inherit pkgs self; };
          module-import = import ./nix/module-import-test.nix { inherit lib pkgs self; };
        }
      );

      apps = forEachSystem (
        _pkgs: system:
        let
          packages = self.packages.${system};
        in
        {
          default = {
            type = "app";
            program = lib.getExe packages.runway;
          };
          schema-test = {
            type = "app";
            program = lib.getExe packages.schema-test;
          };
        }
      );
    };
}
