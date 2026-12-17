import { Button, makeStyles } from '@fluentui/react-components';
import type { Agent, AgentSpec } from '@this/switchboard-api/types.ts';
import { useRef, useState } from 'react';
import { FormDialog } from '../ui/FormDialog.tsx';
import { AreaField } from '../ui/fields.tsx';

const useStyles = makeStyles({ input: { display: 'none' }, choose: { alignSelf: 'flex-start' } });

type Props = {
    title: string;
    submitLabel: string;
    /** The server checks the definition: it knows best what it accepts. */
    submit: (spec: AgentSpec) => Promise<Agent>;
    onDone: (agent: Agent) => void;
    onClose: () => void;
};

/** Reads an agent's definition from a file or pasted text. */
export function ImportDialog({ title, submitLabel, submit, onDone, onClose }: Props) {
    const styles = useStyles();
    const input = useRef<HTMLInputElement>(null);
    const [text, setText] = useState('');
    const send = async () => submit(parse(text));
    return (
        <FormDialog title={title} submitLabel={submitLabel} submit={send} onDone={onDone} onClose={onClose}>
            <Button className={styles.choose} onClick={() => input.current?.click()}>
                Choose a file
            </Button>
            <input
                ref={input}
                className={styles.input}
                type="file"
                accept="application/json,.json"
                aria-label="File with the definition"
                onChange={async (event) => setText((await event.target.files?.[0]?.text()) ?? '')}
            />
            <AreaField
                label="Definition (JSON)"
                isRequired
                isMonospace
                rows={14}
                value={text}
                onChange={setText}
                hint="As this page exports it, or as Claude Managed Agents describes an agent. Its ID and version are left out."
            />
        </FormDialog>
    );
}

function parse(text: string): AgentSpec {
    try {
        return JSON.parse(text);
    } catch (error) {
        throw new Error(`This is not valid JSON: ${error instanceof Error ? error.message : error}`);
    }
}
