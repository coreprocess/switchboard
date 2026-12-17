import {
    Button,
    MessageBar,
    MessageBarActions,
    MessageBarBody,
    MessageBarTitle,
    makeStyles,
} from '@fluentui/react-components';
import { SignInEndedError } from '@this/switchboard-api/error.ts';
import { type ReactNode, useContext } from 'react';
import { SignInContext } from '../signin/SignInContext.ts';

const useStyles = makeStyles({
    body: { whiteSpace: 'pre-wrap', overflowWrap: 'anywhere' },
});

export function errorText(error: unknown): string {
    if (error instanceof TypeError) {
        return 'The server cannot be reached.';
    }
    return error instanceof Error ? error.message : String(error);
}

type Props = { error: unknown; title?: string; actions?: ReactNode };

/** What went wrong, in the server's own words. Shows nothing while there is no error. */
export function ErrorMessage({ error, title, actions }: Props) {
    const styles = useStyles();
    const signIn = useContext(SignInContext)?.signIn;
    if (error === null || error === undefined) {
        return null;
    }
    // leaving the page at once would lose what the person is writing, so they decide when to sign in again
    const signInAgain = error instanceof SignInEndedError ? signIn?.signIn : undefined;
    return (
        <MessageBar intent="error" layout="multiline" role="alert">
            <MessageBarBody className={styles.body}>
                {title !== undefined && <MessageBarTitle>{title}</MessageBarTitle>} {errorText(error)}
                {signInAgain && ' Copy what you do not want to lose, then sign in again.'}
            </MessageBarBody>
            {(actions !== undefined || signInAgain !== undefined) && (
                <MessageBarActions>
                    {signInAgain && <Button onClick={() => signInAgain()}>Sign in again</Button>}
                    {actions}
                </MessageBarActions>
            )}
        </MessageBar>
    );
}
