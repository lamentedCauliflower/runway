# The module's proof: a host with the Worker enabled, its S3 secret and a
# firstVIEW base URL on loopback that answers nothing, boots with its local
# Postgres 18 and RustFS, and the Worker writes a Heartbeat row.
{ pkgs, self }:
pkgs.testers.runNixOSTest {
  name = "runway-worker";

  nodes.machine =
    { pkgs, ... }:
    {
      imports = [ self.nixosModules.default ];

      services = {
        runway = {
          worker = {
            enable = true;
            # Explicit, so the Worker never reaches the real firstVIEW, even
            # on a guest that resolves DNS: nothing listens on 127.0.0.1:1.
            firstViewBaseUrl = "http://127.0.0.1:1";
          };
          # The test's key is in the store; the module's design does not need
          # it to be, and reads the file only at run time.
          s3.secretAccessKeyFile = "${pkgs.writeText "runway-s3-secret" "vm-test-secret"}";
        };
      };

      environment.systemPackages = [ pkgs.postgresql_18 ];
    };

  testScript = ''
    machine.start()
    machine.wait_for_unit("postgresql.service")
    machine.wait_for_unit("rustfs.service")
    machine.wait_for_unit("runway-worker.service")

    # Postgres 18 and RustFS on loopback only, with its console off.
    # The running server's version, not a client's from the test's PATH.
    server_version = machine.succeed(
      "runuser -u postgres -- psql -tAc 'show server_version'"
    ).strip()
    assert server_version.startswith("18."), server_version
    machine.wait_until_succeeds("ss -ltn | grep -q '127.0.0.1:9000'")
    assert "0.0.0.0:9000" not in machine.succeed("ss -ltn")

    # The Worker applies the migrations and writes its Heartbeat.
    machine.wait_until_succeeds(
      "runuser -u postgres -- psql -d runway -tAc 'select count(*) from worker_heartbeat' | grep -qv '^0$'",
      timeout=180,
    )

    # The Worker's unit is the hardened one, with its secret as a credential.
    unit = machine.succeed(
      "systemctl show -p User -p DynamicUser -p NoNewPrivileges -p ProtectSystem runway-worker.service"
    )
    assert "User=runway" in unit
    assert "DynamicUser=yes" in unit
    assert "NoNewPrivileges=yes" in unit
    assert "ProtectSystem=strict" in unit
    # `systemctl show` prints the credential as unprintable, so read the unit.
    assert "LoadCredential=s3-secret:" in machine.succeed("systemctl cat runway-worker.service")

    # The local services are wanted, not required: a restart of either must
    # not stop the Worker with it. `after` keeps the order.
    wants = machine.succeed("systemctl show -p Wants runway-worker.service")
    assert "postgresql.service" in wants
    assert "rustfs.service" in wants
    requires = machine.succeed("systemctl show -p Requires runway-worker.service")
    assert "postgresql.service" not in requires
    assert "rustfs.service" not in requires

    # Stopping it sends SIGTERM, and the Worker exits 0.
    machine.succeed("systemctl stop runway-worker.service")
    assert "ActiveState=inactive" in machine.succeed(
      "systemctl show -p ActiveState runway-worker.service"
    )
    assert "Result=success" in machine.succeed("systemctl show -p Result runway-worker.service")
  '';
}
