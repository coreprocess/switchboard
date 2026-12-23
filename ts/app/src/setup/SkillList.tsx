import { useQuery } from '@tanstack/react-query';
import { skillsQuery } from '../queries.ts';
import { useSpace } from '../spaces/SpaceContext.ts';
import { type IdListProps, NamedList } from './NamedList.tsx';

const WORDS = { add: 'Add a skill', noOther: 'No other skills', none: 'No skills' };

export function SkillList(props: IdListProps) {
    const skills = useQuery(skillsQuery(useSpace().id));
    return <NamedList {...props} all={skills} linkTo={(id) => `/skills/${id}`} words={WORDS} />;
}
