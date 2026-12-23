import { Button, makeStyles, Switch, tokens } from '@fluentui/react-components';
import { DeleteRegular } from '@fluentui/react-icons';
import type { ReactNode } from 'react';
import { useIsEditing } from '../ui/Editing.ts';
import type { ToolSetting } from './toolRules.ts';

const useStyles = makeStyles({
    table: {
        borderCollapse: 'collapse',
        width: '100%',
        maxWidth: '620px',
        '& th': {
            textAlign: 'left',
            padding: '4px 8px',
            fontSize: tokens.fontSizeBase200,
            fontWeight: tokens.fontWeightSemibold,
            color: tokens.colorNeutralForeground2,
        },
        '& td': { padding: '0 8px', borderTop: `1px solid ${tokens.colorNeutralStroke2}` },
        '& td:first-child': { width: '99%', overflowWrap: 'anywhere' },
        '& th:not(:first-child)': { whiteSpace: 'nowrap' },
    },
    hint: { color: tokens.colorNeutralForeground2, fontSize: tokens.fontSizeBase200 },
});

export type ToolRow = {
    name: string;
    hint?: string;
    setting: ToolSetting;
    /** For a row that stands for several tools: whether one of them is enabled. */
    isAnyEnabled?: boolean;
    onChange: (change: Partial<ToolSetting>) => void;
    onRemove?: () => void;
};

/** Which tools agents have, and which of them ask a person first. */
export function ToolRulesTable({ label, rows, footer }: { label: string; rows: ToolRow[]; footer?: ReactNode }) {
    const styles = useStyles();
    const isEditing = useIsEditing();
    return (
        <div>
            <table className={styles.table} aria-label={label}>
                <thead>
                    <tr>
                        <th scope="col">Tool</th>
                        <th scope="col">Enabled</th>
                        <th scope="col">Always ask</th>
                        <th scope="col" aria-label="Remove" />
                    </tr>
                </thead>
                <tbody>
                    {rows.map(({ name, hint, setting, isAnyEnabled = setting.isEnabled, onChange, onRemove }) => (
                        <tr key={name}>
                            <td>
                                {name} {hint !== undefined && <span className={styles.hint}>{hint}</span>}
                            </td>
                            <td>
                                <Switch
                                    aria-label={`${name}: enabled`}
                                    disabled={!isEditing}
                                    checked={setting.isEnabled}
                                    onChange={(_, data) => onChange({ isEnabled: data.checked })}
                                />
                            </td>
                            <td>
                                <Switch
                                    aria-label={`${name}: always ask`}
                                    disabled={!isEditing || !isAnyEnabled}
                                    checked={setting.asksFirst}
                                    onChange={(_, data) => onChange({ asksFirst: data.checked })}
                                />
                            </td>
                            <td>
                                {onRemove !== undefined && isEditing && (
                                    <Button
                                        size="small"
                                        appearance="subtle"
                                        icon={<DeleteRegular />}
                                        aria-label={`Remove the setting of ${name}`}
                                        onClick={onRemove}
                                    />
                                )}
                            </td>
                        </tr>
                    ))}
                </tbody>
            </table>
            {footer}
        </div>
    );
}
