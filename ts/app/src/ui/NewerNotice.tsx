import { Button, MessageBar, MessageBarActions, MessageBarBody, MessageBarTitle } from '@fluentui/react-components';

type Props = {
    /** What someone else saved, for example `version 3`. */
    what: string;
    onTakeOver: () => void;
};

/** Says that someone else saved while this person was editing, and offers to bring both changes together. */
export function NewerNotice({ what, onTakeOver }: Props) {
    return (
        <MessageBar intent="warning" layout="multiline">
            <MessageBarBody>
                <MessageBarTitle>Someone saved {what} meanwhile.</MessageBarTitle> Your changes are still here. When you
                take over, what you changed stays as you wrote it and everything else becomes what they saved.
            </MessageBarBody>
            <MessageBarActions>
                <Button onClick={onTakeOver}>Take over {what}</Button>
            </MessageBarActions>
        </MessageBar>
    );
}
