import { Section } from '../ui/Section.tsx';
import { ToolRulesTable } from './ToolRulesTable.tsx';
import { settingOf, settingOfAll, type ToolRules, withAll, withSetting } from './toolRules.ts';

/** The server's built-in tools (`BUILT_IN_TOOLS`), with what each of them does. */
const TOOLS = {
    bash: 'runs commands',
    read: 'reads files',
    write: 'creates and replaces files',
    edit: 'changes parts of files',
    glob: 'finds files by name',
    grep: 'searches in files',
    web_fetch: 'loads a web address',
    share_file: 'offers a file for download',
    artifact_list: 'lists the artifacts the crew can open',
    artifact_get: 'tells what an artifact is and who can open it',
    artifact_create: 'creates an empty artifact',
    artifact_upload: 'puts files of the sandbox into an artifact',
    artifact_download: 'puts files of an artifact into the sandbox',
    artifact_link: 'makes a link over which a program reads or fills an artifact',
    artifact_recipients: 'finds people and groups to share with',
    artifact_share: 'gives people, groups and crews access to an artifact, or takes it away',
    artifact_update: 'renames an artifact or keeps it longer',
    artifact_delete: 'deletes an artifact',
};

function rowsOf(rules: ToolRules, onChange: (rules: ToolRules) => void) {
    const names = Object.keys(TOOLS);
    const { isAnyEnabled, ...setting } = settingOfAll(rules, names);
    return [
        {
            name: 'All tools',
            setting,
            isAnyEnabled,
            onChange: (change: Parameters<typeof withAll>[2]) => onChange(withAll(rules, names, change)),
        },
        ...Object.entries(TOOLS).map(([name, hint]) => ({
            name,
            hint,
            setting: settingOf(rules, name),
            onChange: (change: Parameters<typeof withSetting>[2]) => onChange(withSetting(rules, name, change)),
        })),
    ];
}

type Props = { rules: ToolRules; onChange: (rules: ToolRules) => void };

export function BuiltInTools({ rules, onChange }: Props) {
    return (
        <Section
            title="Built-in tools"
            about="They work inside the agent’s sandbox and, where Lighttable is set up, with artifacts. A tool that always asks waits until a person allows the call here in the web app."
        >
            <ToolRulesTable label="Built-in tools" rows={rowsOf(rules, onChange)} />
        </Section>
    );
}
