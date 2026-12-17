# The machine agents run commands in. Build it for what runs it, for example:
#   docker build -t switchboard-sandbox sandbox
#   docker buildx build --platform linux/amd64,linux/arm64 -t registry.example.com/switchboard-sandbox --push sandbox
#
# Commands run as root in /workspace: the sandbox itself is the boundary, not a user inside it.
FROM ubuntu:24.04

SHELL ["/bin/bash", "-euo", "pipefail", "-c"]

# HTTPS for the package sources: sandboxes with a limited network reach nothing over plain HTTP
RUN apt-get update \
  && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
    build-essential \
    ca-certificates \
    curl \
    file \
    git \
    jq \
    less \
    openssh-client \
    procps \
    python3 \
    python3-pip \
    python3-venv \
    ripgrep \
    unzip \
    xz-utils \
    zip \
  && rm -rf /var/lib/apt/lists/* \
  && sed -i 's|http://|https://|' /etc/apt/sources.list.d/ubuntu.sources

# Same version as NODE_VERSION in toolchain.env
ARG NODE_VERSION=24.14.1
ARG NODE_SHA256_amd64=84d38715d449447117d05c3e71acd78daa49d5b1bfa8aacf610303920c3322be
ARG NODE_SHA256_arm64=71e427e28b78846f201d4d5ecc30cb13d1508ca099ef3871889a1256c7d6f67e
# Ubuntu's own gh is too old for GitHub's present API
ARG GH_VERSION=2.108.0
ARG GH_SHA256_amd64=09e70fd99387e52be0194131aafbac111d3404970ccc0a936f77654bba5f691e
ARG GH_SHA256_arm64=46bb1b078dc84ce817b6a14dc1eeb3e1d7c7e6c16f61a84b73ed8a2f4466df02
ARG TARGETARCH
RUN node_arch=${TARGETARCH/amd64/x64}; node_sum=NODE_SHA256_$TARGETARCH; gh_sum=GH_SHA256_$TARGETARCH \
  && cd /tmp \
  && curl -fsSL -o node.tar.xz "https://nodejs.org/dist/v$NODE_VERSION/node-v$NODE_VERSION-linux-$node_arch.tar.xz" \
  && curl -fsSL -o gh.tar.gz "https://github.com/cli/cli/releases/download/v$GH_VERSION/gh_${GH_VERSION}_linux_$TARGETARCH.tar.gz" \
  && printf '%s  %s\n' "${!node_sum}" node.tar.xz "${!gh_sum}" gh.tar.gz | sha256sum --check --strict \
  && tar -xJf node.tar.xz -C /usr/local --strip-components=1 --no-same-owner \
    --exclude='*/CHANGELOG.md' --exclude='*/README.md' --exclude='*/include' \
  && tar -xzf gh.tar.gz -C /usr/local --strip-components=1 --no-same-owner --wildcards '*/bin/gh' \
  && rm node.tar.xz gh.tar.gz

# The sandbox belongs to one session: there is no system to protect from `pip install`
RUN printf '[global]\nbreak-system-packages = true\nroot-user-action = ignore\n' >/etc/pip.conf

ENV LANG=C.UTF-8
WORKDIR /workspace
CMD ["sleep", "infinity"]
