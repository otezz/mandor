# Packs programs that are built already: see package/linux.sh.
Name:           mandor
Version:        %{version_}
Release:        %{release_}
Summary:        Run and follow many claude sessions
License:        GPL-3.0-only
URL:            https://github.com/otezz/mandor

# The window was a package of its own.
Obsoletes:      mandor-native < 0.2
Conflicts:      mandor-native

# These are opened while running, so rpm can't see them.
Requires:       libwayland-client
Requires:       libxkbcommon
Requires:       fontconfig
Requires:       vulkan-loader
Recommends:     mesa-vulkan-drivers

%global debug_package %{nil}
%global __os_install_post %{nil}

%description
Mandor runs claude sessions in the background and shows them in a window of
its own, in a browser and on phones.

%install
cp -a %{root_}/. %{buildroot}

%files
%{_bindir}/mandor
%{_bindir}/mandor-native
%{_datadir}/applications/Mandor.desktop
%{_datadir}/icons/hicolor/*/apps/mandor.png
%{_prefix}/lib/systemd/user/mandor.service
