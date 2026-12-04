# Importing the module alone must change nothing: no Postgres, no RustFS, no
# Worker, no assertion. The local stack follows `worker.enable`.
{
  lib,
  pkgs,
  self,
}:
let
  bare =
    (pkgs.nixos {
      imports = [ self.nixosModules.default ];
      system.stateVersion = "25.11";
      # Enough of a host to evaluate its toplevel, and so its assertions.
      fileSystems."/".device = "/dev/null";
      fileSystems."/".fsType = "ext4";
      boot.loader.grub.devices = [ "/dev/sda" ];
    }).config;
in
assert lib.assertMsg (!bare.services.postgresql.enable) "importing the module enabled Postgres";
assert lib.assertMsg (!bare.services.rustfs.enable) "importing the module enabled RustFS";
assert lib.assertMsg (
  !(bare.systemd.services ? runway-worker)
) "importing the module enabled the Worker";
assert lib.assertMsg (lib.isDerivation bare.system.build.toplevel)
  "importing the module alone must evaluate";
pkgs.runCommand "runway-module-import" { } "touch $out"
