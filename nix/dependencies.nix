{ pkgs }:
let
  inherit (pkgs) lib;
  buildLibraries = with pkgs; [
    fontconfig
    freetype
    libx11
    libxcb
    libxkbcommon
    wayland
  ];
in
{
  inherit buildLibraries;

  # GPUI discovers graphics and display libraries at runtime; the player loads libmpv.
  runtimeLibraryPath = lib.makeLibraryPath (buildLibraries ++ (with pkgs; [
    libGL
    mpv-unwrapped
    vulkan-loader
  ]));

  runtimeTools = with pkgs; [
    ffmpeg
    mkvtoolnix-cli
    xdg-utils
  ];
}
