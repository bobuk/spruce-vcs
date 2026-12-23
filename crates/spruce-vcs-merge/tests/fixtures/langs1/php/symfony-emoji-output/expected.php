<?php

use Symfony\Component\Console\Input\InputInterface;
use Symfony\Component\Console\Output\OutputInterface;
use Symfony\Component\Console\Style\SymfonyStyle;

//Ensure texts with emojis don't make longer lines than expected
return function (InputInterface $input, OutputInterface $output): int {
    $output = new SymfonyStyle($input, $output);
    $output->success('Lorem ipsum dolor sit amet');
    $output->success('Lorem ipsum dolor sit amet with one emoji 🎉');
<<<<<<< ours (the statements after import use Symfony\Component\Console\Style\SymfonyStyle;)
    $output->success('Lorem ipsum dolor sit amet with so many of them 👩‍🌾👩‍🌾👩‍🌾👩‍🌾👩‍🌾');

    return 0;
||||||| base
    $output->success('Lorem ipsum dolor sit amet with so many of them 👩‍🌾👩‍🌾👩‍🌾👩‍🌾👩‍🌾');
=======
    $output->success('Lorem ipsum dolor sit amet with so many of them 🌾🌾🌾🌾🌾');
>>>>>>> theirs
};
