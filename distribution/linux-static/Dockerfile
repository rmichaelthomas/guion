# A guion image: the static binary and standard library, nothing else, run as a non-root user.
# Build the root filesystems first with build.sh, then from this folder:
#
#   docker build --platform linux/arm64 -t guion .
#   docker run --rm -v "$PWD:/work" --user "$(id -u):$(id -g)" guion run hello.gu
FROM scratch
ARG TARGETARCH
COPY out/rootfs-${TARGETARCH}/ /
ENV PATH=/usr/local/bin
USER 65532:65532
WORKDIR /work
ENTRYPOINT ["/usr/local/bin/guion"]
