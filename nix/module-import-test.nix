# Importing the module alone must change nothing: no Postgres, no RustFS, no
# Worker or API, no assertion. The local stack follows either service's enable.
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

  # An API-only host takes the module's loopback defaults, brings the local
  # stack with it, and opens no firewall port.
  api =
    (pkgs.nixos {
      imports = [ self.nixosModules.default ];
      system.stateVersion = "25.11";
      services.runway = {
        api.enable = true;
        s3.secretAccessKeyFile = "/run/keys/runway-s3-secret";
      };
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
pkgs.runCommand "runway-module-import" { } "touch $out"
