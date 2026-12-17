import { Badge } from '@fluentui/react-components';

export function ArchivedBadge({ archivedAt }: { archivedAt: string | null | undefined }) {
    return archivedAt ? (
        <Badge appearance="outline" color="informative">
            Archived
        </Badge>
    ) : null;
}
