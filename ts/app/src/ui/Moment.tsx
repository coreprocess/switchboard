import { formatAge, formatMoment } from './format.ts';

export function Moment({ time }: { time: string }) {
    return (
        <time dateTime={time} title={formatMoment(time)}>
            {formatAge(time)}
        </time>
    );
}
