// Short names for the types of the HTTP API; all of them come from the generated schema.

import type { components, paths } from './schema.gen.ts';

type Schemas = components['schemas'];

export type Affected = Schemas['Affected'];
export type Agent = Schemas['Agent'];
/** `Event` in the API; browsers have another type of that name. */
export type AgentEvent = Schemas['Event'];
export type AgentSetup = Schemas['AgentSetup'];
export type AgentStatus = Schemas['AgentStatus'];
export type AgentUpdate = Schemas['AgentUpdate'];
export type Block = Schemas['Block'];
export type BlockKind = Schemas['BlockKind'];
export type Budget = Schemas['Budget'];
export type BudgetOverride = Schemas['BudgetOverride'];
export type BudgetPeriod = Schemas['BudgetPeriod'];
export type Card = Schemas['Card'];
export type CardAction = Schemas['CardAction'];
export type Channel = Schemas['Channel'];
export type ContentBlock = Schemas['ContentBlock'];
export type ContentSource = Schemas['ContentSource'];
export type Credential = Schemas['Credential'];
export type CredentialAuth = Schemas['CredentialAuth'];
export type CredentialCheck = Schemas['CredentialCheck'];
export type Crew = Schemas['Crew'];
/** Which crews a list has: those of one workspace. */
export type CrewFilter = Omit<NonNullable<paths['/v1/crews']['get']['parameters']['query']>, 'before'> & {
    space_id: string;
};
export type CrewStart = Schemas['CrewStart'];
export type CrewView = Schemas['CrewView'];
export type Deviations = Schemas['Deviations'];
export type Effort = Schemas['Effort'];
export type EncodedFile = Schemas['EncodedFile'];
export type Environment = Schemas['Environment'];
export type EnvironmentSpec = Schemas['EnvironmentSpec'];
export type ErrorKind = Schemas['ErrorKind'];
export type FileRef = Schemas['FileRef'];
export type Identity = Schemas['Identity'];
export type Loop = Schemas['Loop'];
export type McpConfiguration = Schemas['McpConfiguration'];
export type Member = Schemas['Member'];
export type Memory = Schemas['Memory'];
export type MemoryAccess = Schemas['MemoryAccess'];
export type MemoryActor = Schemas['MemoryActor'];
export type MemoryRef = Schemas['MemoryRef'];
export type MemoryStore = Schemas['MemoryStore'];
export type MemoryStoreSpec = Schemas['MemoryStoreSpec'];
export type MemoryVersion = Schemas['MemoryVersion'];
export type MessageArtifact = Schemas['MessageArtifact'];
export type MessageInput = Schemas['MessageInput'];
export type ModelChoice = Schemas['ModelChoice'];
export type ModelView = Schemas['ModelView'];
export type Person = Schemas['Person'];
export type ProblemKind = Schemas['ProblemKind'];
export type Places = Schemas['Places'];
export type Processing = Schemas['Processing'];
export type Profession = Schemas['Profession'];
export type ProfessionSpec = Schemas['ProfessionSpec'];
export type ProfessionSummary = Schemas['ProfessionSummary'];
export type Rhythm = Schemas['Rhythm'];
export type Rights = Schemas['Rights'];
export type Sender = Schemas['Sender'];
export type Setup = Schemas['Setup'];
export type SignInConfig = Schemas['SignInConfig'];
export type Skill = Schemas['Skill'];
export type SpaceSpec = Schemas['SpaceSpec'];
export type SpaceView = Schemas['SpaceView'];
export type TextChange = Schemas['TextChange'];
export type TextPreview = Schemas['TextPreview'];
export type ToolDefaults = Schemas['ToolDefaults'];
export type ToolRule = Schemas['ToolRule'];
export type ToolRules = Schemas['ToolRules'];
export type Usage = Schemas['Usage'];
