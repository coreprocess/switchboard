import { useParams } from 'react-router';
import { postedFile } from '../api.ts';
import { DownloadButton } from '../conversation/FileView.tsx';
import { Page } from '../ui/Page.tsx';

/** Where the links to files lead that agents post in channels: who opens one signs in first. */
export function PostedFilePage() {
    const { token = '', name = 'file' } = useParams();
    return (
        <Page title={name} about="An agent posted this file. Open it only if you expect it.">
            <DownloadButton name={name} label="Download" load={() => postedFile(token)} />
        </Page>
    );
}
