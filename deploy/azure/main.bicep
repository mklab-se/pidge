// pidge remote MCP server: Azure infrastructure.
//
// One resource group, one Container App, and the least infrastructure that
// still meets the bar: RBAC-only Key Vault for per-user refresh tokens and
// the token-signing key, a user-assigned managed identity as the only
// principal that can read them, ACR pulls via that same identity (no admin
// user), and logs in Log Analytics.
//
// Deployed in two phases by deploy.sh: first without `image` (so the registry
// exists to build into), then with it.

targetScope = 'resourceGroup'

@description('Azure region. Defaults to the resource group location.')
param location string = resourceGroup().location

@description('Short project name used as the naming stem.')
@minLength(3)
@maxLength(10)
param baseName string = 'pidge'

@description('Deployment environment label, e.g. spike, prod.')
param environment string = 'spike'

@description('Fully qualified container image to run. Empty skips the Container App (phase 1).')
param image string = ''

@description('Comma-separated list of Microsoft account e-mails allowed to sign in.')
param allowedEmails string

@description('Object id of a person who should be able to manage secrets in the vault (optional).')
param vaultAdminObjectId string = ''

@description('Log verbosity for the server (RUST_LOG syntax).')
param logLevel string = 'info'

@description('Custom domain to bind to the Container App ingress, e.g. pidge.mklab.se. Empty skips custom domain binding.')
param customDomain string = ''

@description('Resource id of a managed certificate already provisioned for customDomain. Empty binds the hostname without TLS (Disabled) until the deploy script creates the certificate and redeploys.')
param customDomainCertificateId string = ''

@description('External origin the server treats as its OAuth issuer and callback base. Empty derives it from the Container Apps environment default domain.')
param publicUrlOverride string = ''

@description('Comma-separated additional hostnames the server accepts requests for, besides the public URL host.')
param altHosts string = ''

@description('Comma-separated issuer URLs whose previously issued tokens the server still accepts, for cutover to a new public URL.')
param legacyIssuers string = ''

@description('Replicas kept running. 1 (the default) avoids the cold start on the first call of a conversation and keeps each user\'s index, held sends and undo warm; 0 scales to zero when idle and costs less.')
@minValue(0)
@maxValue(1)
param minReplicas int = 1

@description('Google OAuth "Web application" client id, for connecting Gmail mailboxes (redirect URI <public url>/callback/google). Empty: Gmail cannot be connected.')
param googleClientId string = ''

@description('Secret of the Google OAuth client.')
@secure()
param googleClientSecret string = ''

@description('The server\'s own AI for users without a key of their own: an Ailloy config (YAML) with defaults.eval, optional fallbacks.eval and defaults.chat. Keys never inline: managed_identity, or env TYPESAFE_API_KEY (see aiTypesafeKeyName). Empty: only users\' own keys.')
param aiConfig string = ''

@description('Name of a Key Vault secret holding a TypeSafe key, given to the server as TYPESAFE_API_KEY for aiConfig. Empty: none.')
param aiTypesafeKeyName string = ''

var suffix = uniqueString(resourceGroup().id)
var tags = {
  project: baseName
  environment: environment
  'managed-by': 'bicep'
  repository: 'github.com/mklab-se/pidge'
}

var appName = 'ca-${baseName}-mcp'
var appPort = 8080

// Built-in role definition ids.
var roleKeyVaultSecretsOfficer = 'b86a8fe4-44ce-4948-aee5-eccb2c155cd7'
var roleAcrPull = '7f951dda-4ed3-4680-a7ca-43fe172d538d'
var roleStorageBlobDataContributor = 'ba92f5b4-2d11-453d-a403-e96b0029c9fe'

// ---------------------------------------------------------------------------
// Observability
// ---------------------------------------------------------------------------

resource logs 'Microsoft.OperationalInsights/workspaces@2023-09-01' = {
  name: 'log-${baseName}'
  location: location
  tags: tags
  properties: {
    sku: {
      name: 'PerGB2018'
    }
    retentionInDays: 30
    features: {
      enableLogAccessUsingOnlyResourcePermissions: true
    }
  }
}

// ---------------------------------------------------------------------------
// Identity
// ---------------------------------------------------------------------------

resource identity 'Microsoft.ManagedIdentity/userAssignedIdentities@2023-01-31' = {
  name: 'id-${baseName}-mcp'
  location: location
  tags: tags
}

// ---------------------------------------------------------------------------
// Container registry (pulls via managed identity, admin user disabled)
// ---------------------------------------------------------------------------

resource registry 'Microsoft.ContainerRegistry/registries@2023-07-01' = {
  name: 'cr${baseName}${suffix}'
  location: location
  tags: tags
  sku: {
    name: 'Basic'
  }
  properties: {
    adminUserEnabled: false
    publicNetworkAccess: 'Enabled'
  }
}

resource registryPull 'Microsoft.Authorization/roleAssignments@2022-04-01' = {
  name: guid(registry.id, identity.id, roleAcrPull)
  scope: registry
  properties: {
    roleDefinitionId: subscriptionResourceId('Microsoft.Authorization/roleDefinitions', roleAcrPull)
    principalId: identity.properties.principalId
    principalType: 'ServicePrincipal'
  }
}

// ---------------------------------------------------------------------------
// Key Vault (RBAC authorization, soft delete on)
// ---------------------------------------------------------------------------

resource vault 'Microsoft.KeyVault/vaults@2023-07-01' = {
  name: 'kv-${baseName}-${suffix}'
  location: location
  tags: tags
  properties: {
    tenantId: subscription().tenantId
    sku: {
      family: 'A'
      name: 'standard'
    }
    enableRbacAuthorization: true
    enableSoftDelete: true
    softDeleteRetentionInDays: 30
    // Purge protection is on: a purged vault (and the refresh tokens and
    // signing key it held) cannot be recovered. This is irreversible once
    // set: there is no way to turn it back off for this vault.
    enablePurgeProtection: true
    publicNetworkAccess: 'Enabled'
    networkAcls: {
      bypass: 'AzureServices'
      defaultAction: 'Allow'
    }
  }
}

resource vaultSecretsOfficerApp 'Microsoft.Authorization/roleAssignments@2022-04-01' = {
  name: guid(vault.id, identity.id, roleKeyVaultSecretsOfficer)
  scope: vault
  properties: {
    roleDefinitionId: subscriptionResourceId('Microsoft.Authorization/roleDefinitions', roleKeyVaultSecretsOfficer)
    principalId: identity.properties.principalId
    principalType: 'ServicePrincipal'
  }
}

resource vaultSecretsOfficerHuman 'Microsoft.Authorization/roleAssignments@2022-04-01' = if (!empty(vaultAdminObjectId)) {
  name: guid(vault.id, vaultAdminObjectId, roleKeyVaultSecretsOfficer)
  scope: vault
  properties: {
    roleDefinitionId: subscriptionResourceId('Microsoft.Authorization/roleDefinitions', roleKeyVaultSecretsOfficer)
    principalId: vaultAdminObjectId
    principalType: 'User'
  }
}

// ---------------------------------------------------------------------------
// Container Apps environment (consumption)
// ---------------------------------------------------------------------------

resource containerEnv 'Microsoft.App/managedEnvironments@2024-03-01' = {
  name: 'cae-${baseName}'
  location: location
  tags: tags
  properties: {
    appLogsConfiguration: {
      destination: 'log-analytics'
      logAnalyticsConfiguration: {
        customerId: logs.properties.customerId
        sharedKey: logs.listKeys().primarySharedKey
      }
    }
    workloadProfiles: [
      {
        name: 'Consumption'
        workloadProfileType: 'Consumption'
      }
    ]
  }
}

// ---------------------------------------------------------------------------
// The MCP server
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// Preferences: one small JSON blob per user (categories, rules, policy),
// written only by the app's identity. Tokens and AI keys stay in Key Vault.
// ---------------------------------------------------------------------------

resource storage 'Microsoft.Storage/storageAccounts@2023-05-01' = {
  name: 'st${baseName}${substring(suffix, 0, 8)}'
  location: location
  tags: tags
  sku: {
    name: 'Standard_LRS'
  }
  kind: 'StorageV2'
  properties: {
    allowBlobPublicAccess: false
    allowSharedKeyAccess: false
    minimumTlsVersion: 'TLS1_2'
    supportsHttpsTrafficOnly: true
  }
}

resource blobService 'Microsoft.Storage/storageAccounts/blobServices@2023-05-01' = {
  parent: storage
  name: 'default'
  properties: {
    deleteRetentionPolicy: {
      enabled: true
      days: 14
    }
  }
}

resource prefsContainer 'Microsoft.Storage/storageAccounts/blobServices/containers@2023-05-01' = {
  parent: blobService
  name: 'prefs'
  properties: {
    publicAccess: 'None'
  }
}

// Each request's intent and the tool calls that answered it, one append blob
// per user per day. Kept; nothing deletes it.
resource activityContainer 'Microsoft.Storage/storageAccounts/blobServices/containers@2023-05-01' = {
  parent: blobService
  name: 'activity'
  properties: {
    publicAccess: 'None'
  }
}

// What has been read from receipts, one JSON blob per user, so that a release
// does not read (and pay for) them again.
resource receiptsContainer 'Microsoft.Storage/storageAccounts/blobServices/containers@2023-05-01' = {
  parent: blobService
  name: 'receipts'
  properties: {
    publicAccess: 'None'
  }
}

resource prefsWriter 'Microsoft.Authorization/roleAssignments@2022-04-01' = {
  name: guid(storage.id, identity.id, roleStorageBlobDataContributor)
  scope: storage
  properties: {
    roleDefinitionId: subscriptionResourceId('Microsoft.Authorization/roleDefinitions', roleStorageBlobDataContributor)
    principalId: identity.properties.principalId
    principalType: 'ServicePrincipal'
  }
}

var googleEnabled = !empty(googleClientId) && !empty(googleClientSecret)
var googleSecrets = !googleEnabled ? [] : [
  {
    name: 'google-client-secret'
    value: googleClientSecret
  }
]
var googleEnv = !googleEnabled ? [] : [
  { name: 'PIDGE_GOOGLE_CLIENT_ID', value: googleClientId }
  { name: 'PIDGE_GOOGLE_CLIENT_SECRET', secretRef: 'google-client-secret' }
]

var aiSecrets = empty(aiTypesafeKeyName) ? [] : [
  {
    name: 'typesafe-api-key'
    keyVaultUrl: '${vault.properties.vaultUri}secrets/${aiTypesafeKeyName}'
    identity: identity.id
  }
]
var aiEnv = concat(empty(aiConfig) ? [] : [
  { name: 'PIDGE_MCP_AI_CONFIG', value: aiConfig }
], empty(aiTypesafeKeyName) ? [] : [
  { name: 'TYPESAFE_API_KEY', secretRef: 'typesafe-api-key' }
])

var publicUrl = empty(publicUrlOverride) ? 'https://${appName}.${containerEnv.properties.defaultDomain}' : publicUrlOverride

resource app 'Microsoft.App/containerApps@2024-03-01' = if (!empty(image)) {
  name: appName
  location: location
  tags: tags
  identity: {
    type: 'UserAssigned'
    userAssignedIdentities: {
      '${identity.id}': {}
    }
  }
  properties: {
    managedEnvironmentId: containerEnv.id
    workloadProfileName: 'Consumption'
    configuration: {
      activeRevisionsMode: 'Single'
      ingress: {
        external: true
        targetPort: appPort
        transport: 'auto'
        allowInsecure: false
        customDomains: empty(customDomain) ? [] : [
          {
            name: customDomain
            bindingType: empty(customDomainCertificateId) ? 'Disabled' : 'SniEnabled'
            certificateId: empty(customDomainCertificateId) ? null : customDomainCertificateId
          }
        ]
      }
      registries: [
        {
          server: registry.properties.loginServer
          identity: identity.id
        }
      ]
      secrets: concat(googleSecrets, aiSecrets)
    }
    template: {
      containers: [
        {
          name: 'pidge-mcp'
          image: image
          resources: {
            cpu: json('0.5')
            memory: '1Gi'
          }
          env: concat([
            { name: 'PORT', value: string(appPort) }
            { name: 'RUST_LOG', value: logLevel }
            { name: 'PIDGE_MCP_PUBLIC_URL', value: publicUrl }
            { name: 'PIDGE_MCP_ALLOWED_EMAILS', value: allowedEmails }
            { name: 'PIDGE_MCP_KEYVAULT_URL', value: vault.properties.vaultUri }
            { name: 'AZURE_CLIENT_ID', value: identity.properties.clientId }
            { name: 'PIDGE_MCP_ALT_HOSTS', value: altHosts }
            { name: 'PIDGE_MCP_LEGACY_ISSUERS', value: legacyIssuers }
            { name: 'PIDGE_MCP_LOG_FORMAT', value: 'json' }
            { name: 'PIDGE_MCP_PREFS_URL', value: '${storage.properties.primaryEndpoints.blob}prefs' }
            { name: 'PIDGE_MCP_ACTIVITY_URL', value: '${storage.properties.primaryEndpoints.blob}activity' }
            { name: 'PIDGE_MCP_RECEIPTS_URL', value: '${storage.properties.primaryEndpoints.blob}receipts' }
            // The index is a cache rebuilt from the mailboxes: local disk is enough.
            { name: 'PIDGE_MCP_INDEX_DIR', value: '/tmp/pidge-index' }
          ], googleEnv, aiEnv)
          probes: [
            {
              type: 'Liveness'
              httpGet: {
                path: '/healthz'
                port: appPort
              }
              initialDelaySeconds: 3
              periodSeconds: 30
            }
            {
              type: 'Startup'
              httpGet: {
                path: '/healthz'
                port: appPort
              }
              initialDelaySeconds: 1
              periodSeconds: 2
              failureThreshold: 15
            }
          ]
        }
      ]
      scale: {
        // A single replica is required, for two reasons:
        //  - the short-lived in-memory OAuth state (pending authorizations,
        //    used codes) must be coherent;
        //  - token generations (sign-out everywhere) are cached per process
        //    for up to 5 minutes, so with more replicas a sign-out on one
        //    would take that long to reach the others.
        // minReplicas 1 (the default) keeps it warm: the image pull and
        // container start of a cold scale-from-zero were the slow first call,
        // and an always-on replica keeps each user's index, held sends and
        // undo log between conversations.
        minReplicas: minReplicas
        maxReplicas: 1
      }
    }
  }
  dependsOn: [
    registryPull
    vaultSecretsOfficerApp
    prefsWriter
    prefsContainer
    activityContainer
    receiptsContainer
  ]
}

output registryName string = registry.name
output registryLoginServer string = registry.properties.loginServer
output keyVaultName string = vault.name
output keyVaultUri string = vault.properties.vaultUri
output identityClientId string = identity.properties.clientId
output publicUrl string = publicUrl
output appFqdn string = empty(image) ? '' : app!.properties.configuration.ingress.fqdn
