{
  description = "Starlings: run AI agents on any model, with every action checked before it happens";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    # The exact compiler in rust-toolchain.toml, whatever nixpkgs ships.
    rust-overlay = {
      url = "github:oxalica/rust-overlay";
      inputs.nixpkgs.follows = "nixpkgs";
    };
  };

  outputs =
    { self, nixpkgs, rust-overlay }:
    let
      systems = [ "x86_64-linux" "aarch64-linux" "x86_64-darwin" "aarch64-darwin" ];
      forEachSystem =
        f:
        nixpkgs.lib.genAttrs systems (
          system:
          f (import nixpkgs {
            inherit system;
            overlays = [ rust-overlay.overlays.default ];
          })
        );
    in
    {
      packages = forEachSystem (
        pkgs:
        let
          toolchain = pkgs.rust-bin.fromRustupToolchainFile ./rust-toolchain.toml;
          rustPlatform = pkgs.makeRustPlatform {
            cargo = toolchain;
            rustc = toolchain;
          };
          starlings = rustPlatform.buildRustPackage {
            pname = "starlings";
            version = (builtins.fromTOML (builtins.readFile ./crates/cli/Cargo.toml)).package.version;
            src = pkgs.lib.cleanSource ./.;
            cargoLock.lockFile = ./Cargo.lock;
            # The five programs of a release archive (release.yml builds the same set).
            cargoBuildFlags = [
              "-p" "starlings-cli" "--bins"
              "-p" "starlings-tui"
              "-p" "coding-agent" "--bin" "starlings-code"
            ];
            # nixpkgs builds link OpenSSL and SQLCipher from nixpkgs instead of compiling them in.
            nativeBuildInputs = [ pkgs.perl pkgs.pkg-config ];
            buildInputs = [ pkgs.openssl pkgs.sqlcipher ] ++ pkgs.lib.optionals pkgs.stdenv.hostPlatform.isDarwin [ pkgs.libiconv ];
            # The test suite needs a process sandbox and fixtures outside the build sandbox; CI runs it.
            doCheck = false;
            meta = {
              description = "Run AI agents on any model, with every action checked before it happens";
              homepage = "https://github.com/surya-koritala/Starlings";
              license = pkgs.lib.licenses.asl20;
              mainProgram = "starlings";
            };
          };
        in
        {
          inherit starlings;
          default = starlings;
        }
      );

      # `programs.starlings` and `services.starlings-server` for NixOS, and
      # `programs.starlings` for Home Manager (docs/INSTALL.md).
      nixosModules.default = import ./nix/nixos.nix self;
      homeManagerModules.default = import ./nix/home-manager.nix self;
    };
}
