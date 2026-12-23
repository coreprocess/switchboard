import { makeStyles, Subtitle2 } from '@fluentui/react-components';
import { useQuery } from '@tanstack/react-query';
import type { ProfessionSpec } from '@this/switchboard-api/types.ts';
import { environmentsQuery, memoryStoresQuery, professionsQuery, skillsQuery } from '../queries.ts';
import { useSpace } from '../spaces/SpaceContext.ts';
import { DiffView } from '../ui/DiffView.tsx';
import { useLayoutStyles } from '../ui/useLayoutStyles.ts';
import { PROFESSION_NAMES } from './professionForm.ts';
import { changedParts, partText } from './professionParts.ts';

const useStyles = makeStyles({ title: { margin: '8px 0 6px' } });

type Props = { before: ProfessionSpec; after: ProfessionSpec };

/** What differs between two versions of a profession, part by part. */
export function ProfessionComparison({ before, after }: Props) {
    const styles = useStyles();
    const { quiet } = useLayoutStyles();
    const space = useSpace();
    const skills = useQuery(skillsQuery(space.id)).data ?? [];
    const professions = useQuery(professionsQuery(space.id)).data ?? [];
    const environments = useQuery(environmentsQuery(space.id)).data ?? [];
    const stores = useQuery(memoryStoresQuery(space.id)).data ?? [];
    const names = new Map([...skills, ...professions, ...environments, ...stores].map(({ id, name }) => [id, name]));
    const parts = changedParts(before, after);
    if (parts.length === 0) {
        return <p className={quiet}>Both are the same.</p>;
    }
    return parts.map((part) => (
        <section key={part} aria-label={PROFESSION_NAMES[part]}>
            <Subtitle2 as="h3" block className={styles.title}>
                {PROFESSION_NAMES[part]}
            </Subtitle2>
            <DiffView before={partText(before, part, names)} after={partText(after, part, names)} />
        </section>
    ));
}
