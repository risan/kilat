<?php

namespace App\Models;

class User extends Model
{
    public const ROLE = 'guest';

    public function __construct(private string $name) {}

    public function label(): string
    {
        return $this->name . $this->suffix() . self::ROLE;
    }

    private function suffix(): string { return ''; }
}
