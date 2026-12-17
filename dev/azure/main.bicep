// Development resources: models and sandboxes for running Switchboard on a workstation. Everything lives in one
// resource group; deleting the group removes it completely. Deploy with dev/azure/deploy.sh.
targetScope = 'subscription'

@description('Resource group that holds the development resources.')
param resourceGroupName string

@description('Region of the sandbox group.')
param location string = 'germanywestcentral'

@description('Region of the AI resource. Claude is offered in few regions.')
param modelLocation string = 'swedencentral'

@description('Object ID of the developer who may call the models and manage sandboxes.')
param developerPrincipalId string

@description('Public address the AI resource accepts calls from.')
param developerAddress string

@description('Details the provider requires for Claude deployments: organizationName, countryCode, industry.')
param claudeProviderData object

resource group 'Microsoft.Resources/resourceGroups@2024-03-01' = {
  name: resourceGroupName
  location: location
  tags: {
    purpose: 'switchboard-development'
  }
}

module resources 'resources.bicep' = {
  name: 'switchboard-development'
  scope: group
  params: {
    location: location
    modelLocation: modelLocation
    developerPrincipalId: developerPrincipalId
    developerAddress: developerAddress
    claudeProviderData: claudeProviderData
    nameSuffix: uniqueString(subscription().id, resourceGroupName)
  }
}

output aiResourceId string = resources.outputs.aiResourceId
output aiResourceName string = resources.outputs.aiResourceName
output sandboxGroupName string = resources.outputs.sandboxGroupName
output registryName string = resources.outputs.registryName
