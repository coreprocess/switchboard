#!/usr/bin/env bash
# Turns a container image into a disk image of the sandbox group and prints its ID for SANDBOX_IMAGE_ID. Disk images made
# earlier stay until they are deleted.
#
# For an installation, from the published image:
#   SUBSCRIPTION=<id or name> RESOURCE_GROUP=<name> IMAGE=ghcr.io/coreprocess/switchboard-sandbox:<version> \
#       dev/azure/sandbox-image.sh
#
# For development, without IMAGE: builds sandbox/ in the registry of the resource group first.
set -euo pipefail
cd "$(dirname "$0")/../.."

: "${SUBSCRIPTION:?}" "${RESOURCE_GROUP:?}"
in_group=(--subscription "$SUBSCRIPTION" --resource-group "$RESOURCE_GROUP")
group="$(az resource list "${in_group[@]}" --resource-type Microsoft.App/sandboxGroups --query '[0]' -o json)"
region="$(jq -r .location <<<"$group")"
group_url="https://management.$region.azuredevcompute.io$(jq -r '.id | sub("/providers/Microsoft.App"; ""; "i")' <<<"$group")"

# Secrets reach curl through its standard input, not through its arguments.
call() {
    local method="$1" path="$2" body="${3:-}" token
    token="$(az account get-access-token --subscription "$SUBSCRIPTION" --scope https://dynamicsessions.io/.default \
        --query accessToken -o tsv)"
    {
        printf 'header = "Authorization: Bearer %s"\n' "$token"
        if [ -n "$body" ]; then
            printf 'header = "Content-Type: application/json"\ndata = %s\n' "$(jq -c . <<<"$body" | jq -R .)"
        fi
    } | curl -sS --fail-with-body --max-time 60 -X "$method" -K - "$group_url/$path?api-version=2026-09-01-preview"
}

if [ -n "${IMAGE:-}" ]; then
    request="$(jq -n --arg image "$IMAGE" '{
        labels: {name: ($image | sub("^.*/"; ""))},
        source: {kind: "registry", imageUrl: $image}
    }')"
else
    registry="$(az acr list "${in_group[@]}" --query '[0].name' -o tsv)"
    image="switchboard-sandbox:$(git rev-parse --short HEAD)"
    az acr build "${in_group[@]}" --registry "$registry" --platform linux/amd64 --image "$image" sandbox >&2

    # The sandbox service gets a short-lived token that reads this repository only.
    no_user=00000000-0000-0000-0000-000000000000
    sign_in="$(az acr login --subscription "$SUBSCRIPTION" --name "$registry" --expose-token --query accessToken -o tsv \
        2>/dev/null)"
    pull_token="$(printf 'user = "%s:%s"\n' "$no_user" "$sign_in" | curl -sS --fail-with-body --max-time 60 -K - \
        "https://$registry.azurecr.io/oauth2/token?service=$registry.azurecr.io&scope=repository:${image%:*}:pull" |
        jq -r .access_token)"
    request="$(jq -n --arg image "$registry.azurecr.io/$image" --arg name "$image" --arg user "$no_user" \
        --rawfile token <(printf %s "$pull_token") '{
            labels: {name: $name},
            source: {
                kind: "registry",
                imageUrl: $image,
                authentication: {registryCredentials: {username: $user, token: $token}}
            }
        }')"
fi
id="$(call POST diskimages "$request" | jq -r .id)"
for _ in $(seq 120); do
    status="$(call GET "diskimages/$id")"
    state="$(jq -r .status.state <<<"$status")"
    case "$state" in
    Ready | Succeeded)
        echo "SANDBOX_IMAGE_ID=$id"
        exit 0
        ;;
    Failed)
        jq .status <<<"$status" >&2
        exit 1
        ;;
    esac
    sleep 5
done
echo "The disk image $id is still $state after ten minutes." >&2
exit 1
