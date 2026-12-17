#!/usr/bin/env bash
# Creates or updates the development resources (models and sandboxes) and prints the settings for .env.
#
#   SUBSCRIPTION=<id or name> RESOURCE_GROUP=<name> ORGANIZATION=<name> COUNTRY=<DE> INDUSTRY=<technology> dev/azure/deploy.sh
set -euo pipefail
cd "$(dirname "$0")"

: "${SUBSCRIPTION:?}" "${RESOURCE_GROUP:?}" "${ORGANIZATION:?}" "${COUNTRY:?}" "${INDUSTRY:?}"
location="${LOCATION:-germanywestcentral}"
address="${DEVELOPER_ADDRESS:-$(curl -sS --max-time 15 https://api.ipify.org)}"
# The developer's object ID in the subscription's own tenant: a guest has another one there than at home.
developer="$(az account get-access-token --subscription "$SUBSCRIPTION" --query accessToken -o tsv |
    jq -rR 'split(".")[1] | gsub("-"; "+") | gsub("_"; "/") | . + "=" * ((4 - length % 4) % 4) | @base64d | fromjson | .oid')"
command="${1:-create}" # create or what-if

provider_data="$(jq -cn --arg name "$ORGANIZATION" --arg country "$COUNTRY" --arg industry "$INDUSTRY" \
    '{organizationName: $name, countryCode: $country, industry: $industry}')"

az deployment sub "$command" --subscription "$SUBSCRIPTION" --location "$location" --name switchboard-development \
    --template-file main.bicep \
    --parameters resourceGroupName="$RESOURCE_GROUP" location="$location" developerPrincipalId="$developer" \
    developerAddress="$address" claudeProviderData="$provider_data" \
    ${2:+--query "$2" -o json}
