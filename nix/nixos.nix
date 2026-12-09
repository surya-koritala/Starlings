# NixOS module: `programs.starlings` installs the programs for every user, and
# `services.starlings-server` runs the conversation server as a system service.
#
#   imports = [ inputs.starlings.nixosModules.default ];
#   programs.starlings.enable = true;
#   services.starlings-server = {
#     enable = true;
#     settings = { llm_provider = "anthropic"; default_model = "claude-haiku-5-5"; };
#     environmentFile = "/run/secrets/starlings.env";   # ANTHROPIC_API_KEY=..., STARLINGS_SERVER_TOKEN=...
#   };
self:
{ config, lib, pkgs, ... }:
let
  programs = config.programs.starlings;
  server = config.services.starlings-server;
  toml = pkgs.formats.toml { };
  package = lib.mkOption {
    type = lib.types.package;
    default = self.packages.${pkgs.stdenv.hostPlatform.system}.default;
    defaultText = lib.literalExpression "starlings.packages.\${system}.default";
    description = "The Starlings package.";
  };
in
{
  options.programs.starlings = {
    enable = lib.mkEnableOption "the Starlings programs for every user";
    inherit package;
  };

  options.services.starlings-server = {
    enable = lib.mkEnableOption "starlings-server, the conversation server";
    inherit package;
    user = lib.mkOption {
      type = lib.types.str;
      default = "starlings";
      description = "The user the server runs as; created when it is the default.";
    };
    dataDir = lib.mkOption {
      type = lib.types.path;
      default = "/var/lib/starlings";
      description = "The data directory (database, workspaces, logs).";
    };
    settings = lib.mkOption {
      type = toml.type;
      default = { };
      description = "The server's configuration file (docs/CONFIG_REFERENCE.md); `data_dir` is set from `dataDir`.";
    };
    environmentFile = lib.mkOption {
      type = lib.types.nullOr lib.types.path;
      default = null;
      description = ''
        A file of `NAME=value` lines read by systemd, outside the Nix store: the provider
        key (for example `ANTHROPIC_API_KEY`) and `STARLINGS_SERVER_TOKEN`.
      '';
    };
    environment = lib.mkOption {
      type = lib.types.attrsOf lib.types.str;
      default = { };
      example = { STARLINGS_SERVER_UNIX = "/run/starlings/server.sock"; };
      description = "Environment variables of the server (docs/SERVER_QUICKSTART.md). Nothing secret: these are world-readable.";
    };
  };

  config = lib.mkMerge [
    (lib.mkIf programs.enable { environment.systemPackages = [ programs.package ]; })
    (lib.mkIf server.enable {
      users.users = lib.mkIf (server.user == "starlings") {
        starlings = {
          isSystemUser = true;
          group = "starlings";
          home = server.dataDir;
        };
      };
      users.groups = lib.mkIf (server.user == "starlings") { starlings = { }; };
      systemd.services.starlings-server = {
        description = "Starlings conversation server";
        wantedBy = [ "multi-user.target" ];
        after = [ "network-online.target" ];
        wants = [ "network-online.target" ];
        environment = {
          STARLINGS_CONFIG = toml.generate "starlings-server.toml" (server.settings // { data_dir = toString server.dataDir; });
        } // server.environment;
        serviceConfig = {
          ExecStart = "${server.package}/bin/starlings-server";
          User = server.user;
          StateDirectory = lib.mkIf (server.dataDir == "/var/lib/starlings") "starlings";
          StateDirectoryMode = "0700";
          RuntimeDirectory = "starlings";
          EnvironmentFile = lib.mkIf (server.environmentFile != null) server.environmentFile;
          Restart = "on-failure";
          RestartSec = 5;
          NoNewPrivileges = true;
          ProtectSystem = "strict";
          ProtectHome = true;
          PrivateTmp = true;
          ReadWritePaths = [ server.dataDir ];
        };
      };
    })
  ];
}
