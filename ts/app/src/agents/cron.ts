// The usual cron expressions in words. Whatever is not one of them has none: a wrong translation is worse than none.

const DAYS = ['Sunday', 'Monday', 'Tuesday', 'Wednesday', 'Thursday', 'Friday', 'Saturday'];
const WEEKDAYS = '1,2,3,4,5';
const WEEKEND = '0,6';

/** The numbers a list like `1-5` or `9,17` names; nothing when it is anything else, or leaves the range. */
function numbers(field: string, min: number, max: number): number[] | undefined {
    const found = new Set<number>();
    for (const part of field.split(',')) {
        const [, first, last = first] = /^(\d{1,2})(?:-(\d{1,2}))?$/.exec(part) ?? [];
        if (first === undefined || Number(first) < min || Number(last) > max || Number(first) > Number(last)) {
            return undefined;
        }
        for (let number = Number(first); number <= Number(last); number++) {
            found.add(number);
        }
    }
    return [...found].sort((one, other) => one - other);
}

/** “Monday, Tuesday and Friday”. */
function listed(words: string[]): string {
    return words.length === 1 ? words.join() : `${words.slice(0, -1).join(', ')} and ${words.at(-1)}`;
}

/** Steps that begin anew every hour or day without a shorter one in between. */
function steps(field: string, whole: number): number | undefined {
    const step = Number(/^\*\/(\d{1,2})$/.exec(field)?.[1]);
    return step > 1 && whole % step === 0 ? step : undefined;
}

function withinDay(minute: string, hour: string): string | undefined {
    const minutes = steps(minute, 60);
    if (minutes !== undefined && hour === '*') {
        return `every ${minutes} minutes`;
    }
    const [at, ...more] = numbers(minute, 0, 59) ?? [];
    if (at === undefined || more.length > 0) {
        return undefined;
    }
    const past = at === 0 ? '' : `, ${at} minutes past`;
    if (hour === '*') {
        return `every hour${past}`;
    }
    const hours = steps(hour, 24);
    return hours === undefined ? undefined : `every ${hours} hours${past}`;
}

function clockTimes(minute: string, hour: string): string | undefined {
    const [at, ...more] = numbers(minute, 0, 59) ?? [];
    const hours = numbers(hour, 0, 23);
    if (at === undefined || more.length > 0 || hours === undefined) {
        return undefined;
    }
    const two = (number: number) => String(number).padStart(2, '0');
    return listed(hours.map((one) => `${two(one)}:${two(at)}`));
}

function days(dayOfMonth: string, dayOfWeek: string): string | undefined {
    if (dayOfWeek === '*') {
        const [day, ...more] = numbers(dayOfMonth, 1, 31) ?? [];
        if (dayOfMonth === '*') {
            return 'every day';
        }
        return day === undefined || more.length > 0 ? undefined : `on day ${day} of every month`;
    }
    // both at once would mean either of them
    const week = dayOfMonth === '*' ? numbers(dayOfWeek, 0, 7) : undefined;
    if (week === undefined) {
        return undefined;
    }
    // Sunday is 0 and 7
    const known = [...new Set(week.map((day) => day % 7))].sort((one, other) => one - other);
    switch (known.join()) {
        case WEEKDAYS:
            return 'weekdays';
        case WEEKEND:
            return 'weekends';
        default:
            return known.length === 7 ? 'every day' : `every ${listed(known.flatMap((day) => DAYS[day] ?? []))}`;
    }
}

/** “weekdays at 09:00”; nothing for an expression that is not a usual one. */
export function cronText(expression: string): string | undefined {
    const [minute, hour, dayOfMonth, month, dayOfWeek, ...rest] = expression.trim().split(/\s+/);
    if (!minute || !hour || !dayOfMonth || !dayOfWeek || month !== '*' || rest.length > 0) {
        return undefined;
    }
    const on = days(dayOfMonth, dayOfWeek);
    const repeated = withinDay(minute, hour);
    if (repeated !== undefined) {
        return on === 'every day' ? repeated : undefined;
    }
    const at = clockTimes(minute, hour);
    return on === undefined || at === undefined ? undefined : `${on} at ${at}`;
}
