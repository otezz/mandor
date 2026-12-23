# Packs a program that is built already: see package-rpm.sh.
Name:           mandor-native
Version:        %{version_}
Release:        %{release_}
Summary:        A native window for Mandor's claude sessions
License:        MIT
URL:            https://github.com/otezz/mandor

# These are opened while running, so rpm can't see them.
Requires:       libwayland-client
Requires:       libxkbcommon
Requires:       fontconfig
Requires:       vulkan-loader
Recommends:     mesa-vulkan-drivers
Recommends:     mandor

%global debug_package %{nil}
%global __os_install_post %{nil}

%description
A client of a running Mandor, on this computer or another one. It shows the
same sessions as Mandor's own window and either can be used.

%install
install -Dm755 %{program} %{buildroot}%{_bindir}/mandor-native
install -Dm644 %{source}/native/linux/com.otezz.mandor-native.desktop \
    %{buildroot}%{_datadir}/applications/com.otezz.mandor-native.desktop
install -Dm644 %{source}/src-tauri/icons/32x32.png \
    %{buildroot}%{_datadir}/icons/hicolor/32x32/apps/mandor-native.png
install -Dm644 %{source}/src-tauri/icons/128x128.png \
    %{buildroot}%{_datadir}/icons/hicolor/128x128/apps/mandor-native.png
install -Dm644 %{source}/src-tauri/icons/128x128@2x.png \
    %{buildroot}%{_datadir}/icons/hicolor/256x256/apps/mandor-native.png

%files
%{_bindir}/mandor-native
%{_datadir}/applications/com.otezz.mandor-native.desktop
%{_datadir}/icons/hicolor/*/apps/mandor-native.png
