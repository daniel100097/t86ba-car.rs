# Cross compiler and tools for os/. The Rust programs build outside of it.
#   docker build -t car-rs-kernel os
FROM debian:trixie
RUN apt-get update && apt-get install -y --no-install-recommends \
    build-essential gcc-arm-linux-gnueabihf binutils-arm-none-eabi gcc-arm-none-eabi \
    libc6-dev-armhf-cross flex bison bc libssl-dev libelf-dev device-tree-compiler \
    u-boot-tools cpio kmod rsync xz-utils python3 python3-setuptools python3-dev swig \
    python3-pyelftools qemu-system-arm qemu-user-static ca-certificates git curl \
    libusb-1.0-0-dev pkg-config zlib1g-dev perl file squashfs-tools mtd-utils ccache \
    libgnutls28-dev lz4 zstd
