param location string
param modelLocation string
param developerPrincipalId string
param developerAddress string
param claudeProviderData object
param nameSuffix string

// Built-in roles.
var cognitiveServicesUserRoleId = 'a97b65f3-24c7-4388-baec-2e87135dc908'
var sandboxDataOwnerRoleId = 'c24cf47c-5077-412d-a19c-45202126392c'

var openAiModels = [
  {
    name: 'gpt-6-sol'
    version: '2026-09-22'
  }
  {
    name: 'gpt-5.6-luna'
    version: '2026-07-09'
  }
]

resource ai 'Microsoft.CognitiveServices/accounts@2025-06-01' = {
  name: 'ai-switchboard-${nameSuffix}'
  location: modelLocation
  kind: 'AIServices'
  sku: {
    name: 'S0'
  }
  identity: {
    type: 'SystemAssigned'
  }
  properties: {
    customSubDomainName: 'ai-switchboard-${nameSuffix}'
    // Calls need a Microsoft Entra ID token; there are no keys.
    disableLocalAuth: true
    publicNetworkAccess: 'Enabled'
    networkAcls: {
      defaultAction: 'Deny'
      ipRules: [
        {
          value: developerAddress
        }
      ]
    }
  }
}

// One deployment at a time: the provider rejects parallel changes to an account.
@batchSize(1)
resource openAiDeployments 'Microsoft.CognitiveServices/accounts/deployments@2025-06-01' = [
  for model in openAiModels: {
    parent: ai
    name: model.name
    sku: {
      name: 'DataZoneStandard'
      capacity: 300
    }
    properties: {
      model: {
        format: 'OpenAI'
        name: model.name
        version: model.version
      }
    }
  }
]

resource claudeDeployment 'Microsoft.CognitiveServices/accounts/deployments@2025-10-01-preview' = {
  parent: ai
  name: 'claude-opus-5-5'
  sku: {
    name: 'GlobalStandard'
    capacity: 200
  }
  properties: {
    model: {
      format: 'Anthropic'
      name: 'claude-opus-5-5'
      version: '2'
    }
    #disable-next-line BCP037
    modelProviderData: claudeProviderData
  }
  dependsOn: [
    openAiDeployments
  ]
}

resource developerModelUser 'Microsoft.Authorization/roleAssignments@2022-04-01' = {
  scope: ai
  name: guid(ai.id, developerPrincipalId, cognitiveServicesUserRoleId)
  properties: {
    principalId: developerPrincipalId
    principalType: 'User'
    roleDefinitionId: subscriptionResourceId('Microsoft.Authorization/roleDefinitions', cognitiveServicesUserRoleId)
  }
}

resource sandboxGroup 'Microsoft.App/sandboxGroups@2026-07-01' = {
  name: 'sbg-switchboard'
  location: location
  // The provider rejects a group without a properties object.
  properties: {}
}

resource developerSandboxOwner 'Microsoft.Authorization/roleAssignments@2022-04-01' = {
  scope: sandboxGroup
  name: guid(sandboxGroup.id, developerPrincipalId, sandboxDataOwnerRoleId)
  properties: {
    principalId: developerPrincipalId
    principalType: 'User'
    roleDefinitionId: subscriptionResourceId('Microsoft.Authorization/roleDefinitions', sandboxDataOwnerRoleId)
  }
}

// Holds builds of sandbox/ on their way into a disk image of the sandbox group (dev/azure/sandbox-image.sh).
resource registry 'Microsoft.ContainerRegistry/registries@2025-04-01' = {
  name: 'acrswitchboard${nameSuffix}'
  location: location
  sku: {
    name: 'Basic'
  }
  properties: {
    // Pulls and pushes need a Microsoft Entra ID sign-in.
    adminUserEnabled: false
    anonymousPullEnabled: false
  }
}

output aiResourceId string = ai.id
output aiResourceName string = ai.name
output sandboxGroupName string = sandboxGroup.name
output registryName string = registry.name
