import { colorOf, initialOf } from "../lib/format";
import { cn } from "../lib/cn";

export function Avatar({
  name,
  email,
  size = 36,
  className,
}: {
  name: string;
  email: string;
  size?: number;
  className?: string;
}) {
  return (
    <div
      aria-hidden
      className={cn("flex shrink-0 select-none items-center justify-center rounded-full font-semibold text-white", className)}
      style={{ width: size, height: size, background: colorOf(email || name), fontSize: Math.round(size * 0.42) }}
    >
      {initialOf(name, email)}
    </div>
  );
}
