import { useQuery } from '@tanstack/react-query';
import { professionsQuery } from '../queries.ts';
import { useSpace } from '../spaces/SpaceContext.ts';
import { type IdListProps, NamedList } from './NamedList.tsx';

const WORDS = { add: 'Add a profession', noOther: 'No other professions', none: 'No professions' };

export function ProfessionList(props: IdListProps) {
    const professions = useQuery(professionsQuery(useSpace().id));
    return <NamedList {...props} all={professions} linkTo={(id) => `/professions/${id}`} words={WORDS} />;
}
