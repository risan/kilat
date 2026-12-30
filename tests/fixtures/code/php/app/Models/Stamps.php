<?php

namespace App\Models;

trait Stamps
{
    public function stamp(): int { return strlen('x'); }
}
