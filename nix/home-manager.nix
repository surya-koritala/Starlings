# Home Manager module: `programs.starlings`.
#
#   imports = [ inputs.starlings.homeManagerModules.default ];
#   programs.starlings = {
#     enable = true;
#     settings = { llm_provider = "anthropic"; default_model = "claude-haiku-5-5"; };
#   };
#
# `settings` is written as the configuration file (see docs/CONFIG_REFERENCE.md). Keys
# belong in the environment or in the keychain (`starlings setup`), not in the Nix store.
self:
{ config, lib, pkgs, ... }:
let
  cfg = config.programs.starlings;
  toml = pkgs.formats.toml { };
  configDir =
    if pkgs.stdenv.hostPlatform.isDarwin then "Library/Application Support/starlings" else "${config.xdg.configHome}/starlings";
in
{
  options.programs.starlings = {
    enable = lib.mkEnableOption "Starlings, the terminal agent";
    package = lib.mkOption {
      type = lib.types.package;
      default = self.packages.${pkgs.stdenv.hostPlatform.system}.default;
      defaultText = lib.literalExpression "starlings.packages.\${system}.default";
      description = "The Starlings package to install.";
    };
    settings = lib.mkOption {
      type = toml.type;
      default = { };
      example = lib.literalExpression ''{ llm_provider = "anthropic"; budgets.max_steps = 80; }'';
      description = ''
        The configuration file as an attribute set. When empty no file is written and
        `starlings setup` manages it. A file written from here is read-only:
        `starlings config set` cannot change it.
      '';
    };
    enableBashCompletion = lib.mkEnableOption "Starlings completion for bash" // { default = true; };
    enableZshCompletion = lib.mkEnableOption "Starlings completion for zsh" // { default = true; };
    enableFishCompletion = lib.mkEnableOption "Starlings completion for fish" // { default = true; };
  };

  config = lib.mkIf cfg.enable {
    home.packages = [ cfg.package ];
    home.file."${if pkgs.stdenv.hostPlatform.isDarwin then configDir else lib.removePrefix "${config.home.homeDirectory}/" configDir}/config.toml" =
      lib.mkIf (cfg.settings != { }) { source = toml.generate "starlings-config.toml" cfg.settings; };
    programs.bash.initExtra = lib.mkIf cfg.enableBashCompletion ''
      eval "$(${lib.getExe cfg.package} completion bash)"
    '';
    programs.zsh.initContent = lib.mkIf cfg.enableZshCompletion ''
      eval "$(${lib.getExe cfg.package} completion zsh)"
    '';
    programs.fish.interactiveShellInit = lib.mkIf cfg.enableFishCompletion ''
      ${lib.getExe cfg.package} completion fish | source
    '';
  };
}
